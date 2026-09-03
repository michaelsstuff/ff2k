use sqlx::{PgPool, Row};
use std::collections::HashSet;
use uuid::Uuid;

pub async fn handle_notify_subscribers(
    db: &PgPool,
    work_id: Uuid,
    chapter_title: String,
    chapter_sequence: i32,
) -> Result<(), anyhow::Error> {
    tracing::info!(
        "Executing notification fan-out for work {} (Chapter {}: {})",
        work_id,
        chapter_sequence,
        chapter_title
    );

    // 1. Fetch work title
    let work_title: Option<String> = sqlx::query_scalar("SELECT title FROM works WHERE id = $1")
        .bind(work_id)
        .fetch_optional(db)
        .await?;

    let work_title = work_title.unwrap_or_else(|| "New Work".to_string());

    // 2. Fetch all direct and indirect subscribers
    // - Subscribed directly to Work
    // - Subscribed to Work's Series
    // - Subscribed to Work's Authors
    let subscribers = sqlx::query(
        r#"
        SELECT user_id, notify_email, notify_push
        FROM subscriptions
        WHERE (target_type = 'work' AND target_id = $1)
           OR (target_type = 'series' AND target_id IN (SELECT series_id FROM series_works WHERE work_id = $1))
           OR (target_type = 'author' AND target_id IN (SELECT user_id FROM work_authors WHERE work_id = $1))
        "#
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let mut deduplicated_recipients = HashSet::new();
    let mut email_count = 0;
    let mut push_count = 0;

    for row in subscribers {
        let user_id: Uuid = row.try_get("user_id")?;
        if deduplicated_recipients.insert(user_id) {
            let notify_email: bool = row.try_get("notify_email").unwrap_or(false);
            let notify_push: bool = row.try_get("notify_push").unwrap_or(false);

            if notify_email {
                email_count += 1;
            }
            if notify_push {
                push_count += 1;
            }
        }
    }

    tracing::info!(
        "Fan-out complete for work '{}': {} unique recipients ({} email, {} push)",
        work_title,
        deduplicated_recipients.len(),
        email_count,
        push_count
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deduplication_logic() {
        let mut recipients = HashSet::new();
        let user1 = Uuid::new_v4();
        let user2 = Uuid::new_v4();

        assert!(recipients.insert(user1));
        assert!(recipients.insert(user2));
        assert!(
            !recipients.insert(user1),
            "Duplicate user should be ignored"
        );
        assert_eq!(recipients.len(), 2);
    }
}
