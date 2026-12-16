use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Type;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "global_tag_type", rename_all = "snake_case")]
pub enum GlobalTagType {
    Category,
    Flavor,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "scoped_tag_type", rename_all = "snake_case")]
pub enum ScopedTagType {
    Character,
    Relation,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct GlobalTag {
    pub id: Uuid,
    pub tag_type: GlobalTagType,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Fandom {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub parent_fandom_id: Option<Uuid>,
    pub description: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ScopedTag {
    pub id: Uuid,
    pub fandom_id: Uuid,
    pub tag_type: ScopedTagType,
    pub canonical_name: String,
    pub slug: String,
    pub is_canonical: bool,
    pub canonical_tag_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TagAlias {
    pub id: Uuid,
    pub scoped_tag_id: Uuid,
    pub alias_name: String,
    pub normalized_alias: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct FandomTag {
    pub name: String,
    pub slug: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct WorkTag {
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
}
