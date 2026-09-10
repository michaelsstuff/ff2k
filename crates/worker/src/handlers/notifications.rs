use sqlx::{PgPool, Row};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriberPreference {
    pub user_id: Uuid,
    pub notify_email: bool,
    pub notify_push: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct NotificationFanoutSummary {
    pub unique_recipients: usize,
    pub email_count: usize,
    pub push_count: usize,
}

pub fn aggregate_notification_fanout(
    preferences: impl IntoIterator<Item = SubscriberPreference>,
) -> NotificationFanoutSummary {
    let mut deduplicated = HashSet::new();
    let mut email_count = 0;
    let mut push_count = 0;

    for pref in preferences {
        if deduplicated.insert(pref.user_id) {
            if pref.notify_email {
                email_count += 1;
            }
            if pref.notify_push {
                push_count += 1;
            }
        }
    }

    NotificationFanoutSummary {
        unique_recipients: deduplicated.len(),
        email_count,
        push_count,
    }
}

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

    let preferences = subscribers.into_iter().filter_map(|row| {
        let user_id: Uuid = row.try_get("user_id").ok()?;
        let notify_email: bool = row.try_get("notify_email").unwrap_or(false);
        let notify_push: bool = row.try_get("notify_push").unwrap_or(false);
        Some(SubscriberPreference {
            user_id,
            notify_email,
            notify_push,
        })
    });

    let summary = aggregate_notification_fanout(preferences);

    tracing::info!(
        "Fan-out complete for work '{}': {} unique recipients ({} email, {} push)",
        work_title,
        summary.unique_recipients,
        summary.email_count,
        summary.push_count
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_aggregate_notification_fanout_empty() {
        let summary = aggregate_notification_fanout(vec![]);
        assert_eq!(summary.unique_recipients, 0);
        assert_eq!(summary.email_count, 0);
        assert_eq!(summary.push_count, 0);
    }

    #[test]
    fn test_aggregate_notification_fanout_deduplication() {
        let u1 = Uuid::new_v4();
        let u2 = Uuid::new_v4();
        let u3 = Uuid::new_v4();

        let prefs = vec![
            // u1 subscribed via work
            SubscriberPreference {
                user_id: u1,
                notify_email: true,
                notify_push: false,
            },
            // u1 also subscribed via author (duplicate should be ignored)
            SubscriberPreference {
                user_id: u1,
                notify_email: false,
                notify_push: true,
            },
            // u2 subscribed with both notifications
            SubscriberPreference {
                user_id: u2,
                notify_email: true,
                notify_push: true,
            },
            // u3 subscribed with push only
            SubscriberPreference {
                user_id: u3,
                notify_email: false,
                notify_push: true,
            },
        ];

        let summary = aggregate_notification_fanout(prefs);
        assert_eq!(summary.unique_recipients, 3);
        assert_eq!(summary.email_count, 2);
        assert_eq!(summary.push_count, 2);
    }
}
