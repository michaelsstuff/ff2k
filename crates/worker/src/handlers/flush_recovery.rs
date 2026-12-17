use deadpool_redis::redis::{AsyncCommands, Script};
use std::sync::LazyLock;
use std::time::Duration;

/// Safety TTL for temporary flushing keys in Redis (1 hour).
pub const FLUSH_KEY_TTL_SECS: i64 = 3600;

/// Minimum age (in seconds) a flushing key must reach before another worker
/// treats it as orphaned from a crashed worker and recovers it.
pub const ORPHAN_GRACE_SECS: i64 = 120;

/// Maximum remaining TTL for a flushing key to be considered orphaned.
pub const ORPHAN_MAX_TTL_SECS: i64 = FLUSH_KEY_TTL_SECS - ORPHAN_GRACE_SECS;

/// Maximum elapsed wall time since renaming a pending key before starting a Postgres
/// write transaction. Combined with [`FLUSH_DB_STATEMENT_TIMEOUT_MS`], this keeps active
/// DB writes strictly inside [`ORPHAN_GRACE_SECS`] (60s + 45s = 105s < 120s).
pub const FLUSH_LEASE_CUTOFF_SECS: u64 = 60;

/// Transaction-local Postgres `statement_timeout` (in milliseconds) applied to flush writes
/// so stalled queries roll back before another worker can recover the flushing key.
pub const FLUSH_DB_STATEMENT_TIMEOUT_MS: u64 = 45_000;

static REMERGE_HASH_SCRIPT: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r#"
        local src = KEYS[1]
        local dst = KEYS[2]
        local max_ttl = tonumber(ARGV[1])
        if redis.call('EXISTS', src) == 0 then
            return 0
        end
        if max_ttl >= 0 then
            local ttl = redis.call('TTL', src)
            if ttl == -2 or ttl > max_ttl then
                return 0
            end
        end
        local entries = redis.call('HGETALL', src)
        for i = 1, #entries, 2 do
            local delta = tonumber(entries[i + 1])
            if delta and delta ~= 0 then
                redis.call('HINCRBY', dst, entries[i], delta)
            end
        end
        redis.call('DEL', src)
        return 1
        "#,
    )
});

static REMERGE_SET_SCRIPT: LazyLock<Script> = LazyLock::new(|| {
    Script::new(
        r#"
        local src = KEYS[1]
        local dst = KEYS[2]
        local max_ttl = tonumber(ARGV[1])
        if redis.call('EXISTS', src) == 0 then
            return 0
        end
        if max_ttl >= 0 then
            local ttl = redis.call('TTL', src)
            if ttl == -2 or ttl > max_ttl then
                return 0
            end
        end
        redis.call('SUNIONSTORE', dst, dst, src)
        redis.call('DEL', src)
        return 1
        "#,
    )
});

/// Atomically merges all integer counts from `src` hash into `dst` hash via `HINCRBY`
/// and deletes `src`.
///
/// When `max_ttl >= 0`, recovery only proceeds if `src` has no TTL (`-1`) or its
/// remaining TTL is `<= max_ttl` (preventing interference with active in-flight flushes).
/// When `max_ttl < 0`, `src` is re-merged unconditionally (used for immediate rollback
/// on a DB error in the owning worker).
pub async fn remerge_hash(
    conn: &mut deadpool_redis::Connection,
    src_key: &str,
    dst_key: &str,
    max_ttl: i64,
) -> Result<bool, deadpool_redis::redis::RedisError> {
    let merged: i32 = REMERGE_HASH_SCRIPT
        .key(src_key)
        .key(dst_key)
        .arg(max_ttl)
        .invoke_async(conn)
        .await?;

    Ok(merged == 1)
}

/// Atomically unions all members from `src` set back into `dst` set and deletes `src`.
///
/// Follows the same `max_ttl` semantics as [`remerge_hash`].
pub async fn remerge_set(
    conn: &mut deadpool_redis::Connection,
    src_key: &str,
    dst_key: &str,
    max_ttl: i64,
) -> Result<bool, deadpool_redis::redis::RedisError> {
    let merged: i32 = REMERGE_SET_SCRIPT
        .key(src_key)
        .key(dst_key)
        .arg(max_ttl)
        .invoke_async(conn)
        .await?;

    Ok(merged == 1)
}

/// Deletes a flushed Redis key after Postgres commits, retrying up to 2 additional times
/// with fresh pooled connections on transient Redis errors.
///
/// If all attempts fail, emits a structured `error!` log so alerting can detect a potential
/// at-least-once recount once the orphan grace period elapses.
pub async fn delete_flushing_key_with_retry(
    conn: &mut deadpool_redis::Connection,
    redis_pool: &deadpool_redis::Pool,
    key: &str,
    context: &str,
) {
    let backoffs_ms = [50u64, 150];
    let mut last_err: Option<String> = None;

    for attempt in 0..=backoffs_ms.len() {
        let del_res = if attempt == 0 {
            conn.del::<_, ()>(key).await.map_err(|e| e.to_string())
        } else {
            match redis_pool.get().await {
                Ok(mut fresh_conn) => fresh_conn
                    .del::<_, ()>(key)
                    .await
                    .map_err(|e| e.to_string()),
                Err(e) => Err(format!("redis pool error: {e:?}")),
            }
        };

        match del_res {
            Ok(()) => return,
            Err(e) => {
                last_err = Some(e);
                if let Some(&delay_ms) = backoffs_ms.get(attempt) {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
            }
        }
    }

    tracing::error!(
        key = %key,
        context = %context,
        error = ?last_err,
        orphan_grace_secs = ORPHAN_GRACE_SECS,
        "Failed to delete flushed Redis key after retries; orphan recovery may re-flush this batch (at-least-once)"
    );
}

/// Scans Redis for flushing hash keys matching `pattern` that have aged past the
/// orphan grace period (`TTL <= max_ttl`) and atomically re-merges them into `pending_key`.
pub async fn recover_orphaned_hashes(
    conn: &mut deadpool_redis::Connection,
    pattern: &str,
    pending_key: &str,
    max_ttl: i64,
) -> Result<u64, deadpool_redis::redis::RedisError> {
    let mut cursor: u64 = 0;
    let mut recovered: u64 = 0;

    loop {
        let (next_cursor, keys): (u64, Vec<String>) = deadpool_redis::redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(pattern)
            .arg("COUNT")
            .arg(100)
            .query_async(conn)
            .await?;

        for key in keys {
            if remerge_hash(conn, &key, pending_key, max_ttl).await? {
                recovered += 1;
            }
        }

        if next_cursor == 0 {
            break;
        }
        cursor = next_cursor;
    }

    Ok(recovered)
}

/// Scans Redis for flushing set keys matching `pattern` that have aged past the
/// orphan grace period (`TTL <= max_ttl`) and atomically re-merges them into `pending_key`.
pub async fn recover_orphaned_sets(
    conn: &mut deadpool_redis::Connection,
    pattern: &str,
    pending_key: &str,
    max_ttl: i64,
) -> Result<u64, deadpool_redis::redis::RedisError> {
    let mut cursor: u64 = 0;
    let mut recovered: u64 = 0;

    loop {
        let (next_cursor, keys): (u64, Vec<String>) = deadpool_redis::redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(pattern)
            .arg("COUNT")
            .arg(100)
            .query_async(conn)
            .await?;

        for key in keys {
            if remerge_set(conn, &key, pending_key, max_ttl).await? {
                recovered += 1;
            }
        }

        if next_cursor == 0 {
            break;
        }
        cursor = next_cursor;
    }

    Ok(recovered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_flush_timeout_stays_within_orphan_grace_window() {
        let max_db_window_ms = FLUSH_LEASE_CUTOFF_SECS * 1000 + FLUSH_DB_STATEMENT_TIMEOUT_MS;
        let orphan_grace_ms = (ORPHAN_GRACE_SECS as u64) * 1000;
        assert!(
            max_db_window_ms < orphan_grace_ms,
            "lease cutoff + statement_timeout ({}ms) must stay strictly below orphan grace ({}ms)",
            max_db_window_ms,
            orphan_grace_ms
        );
    }
}
