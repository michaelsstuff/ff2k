use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Type;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[sqlx(type_name = "subscription_target", rename_all = "snake_case")]
pub enum SubscriptionTarget {
    Work,
    Series,
    Author,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Subscription {
    pub id: Uuid,
    pub user_id: Uuid,
    pub target_type: SubscriptionTarget,
    pub target_id: Uuid,
    pub notify_email: bool,
    pub notify_push: bool,
    pub created_at: DateTime<Utc>,
}
