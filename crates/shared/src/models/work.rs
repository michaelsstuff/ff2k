use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Type;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "content_rating", rename_all = "snake_case")]
pub enum ContentRating {
    General,
    Teen,
    Mature,
    Explicit,
}

impl ContentRating {
    pub fn is_adult(&self) -> bool {
        matches!(self, ContentRating::Mature | ContentRating::Explicit)
    }

    pub fn typical_age_range(&self) -> &'static str {
        match self {
            ContentRating::General => "all",
            ContentRating::Teen => "13-17",
            ContentRating::Mature => "18+",
            ContentRating::Explicit => "18+",
        }
    }

    pub fn schema_content_rating(&self) -> &'static str {
        match self {
            ContentRating::General => "General Audiences",
            ContentRating::Teen => "Teen And Up",
            ContentRating::Mature => "Mature",
            ContentRating::Explicit => "Explicit",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            ContentRating::General => "General Audiences",
            ContentRating::Teen => "Teen And Up",
            ContentRating::Mature => "Mature",
            ContentRating::Explicit => "Explicit (18+)",
        }
    }

    pub fn css_class(&self) -> &'static str {
        match self {
            ContentRating::General => "general",
            ContentRating::Teen => "teen",
            ContentRating::Mature => "mature",
            ContentRating::Explicit => "explicit",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "work_status", rename_all = "snake_case")]
pub enum WorkStatus {
    Draft,
    Published,
    HeldForReview,
    Archived,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema, Default,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "completion_status", rename_all = "snake_case")]
pub enum CompletionStatus {
    #[default]
    InProgress,
    Complete,
    Abandoned,
}

impl CompletionStatus {
    pub fn label(&self) -> &'static str {
        match self {
            CompletionStatus::InProgress => "In Progress",
            CompletionStatus::Complete => "Complete",
            CompletionStatus::Abandoned => "Abandoned",
        }
    }

    pub fn badge_class(&self) -> &'static str {
        match self {
            CompletionStatus::InProgress => "badge-in-progress",
            CompletionStatus::Complete => "badge-complete",
            CompletionStatus::Abandoned => "badge-abandoned",
        }
    }
}

impl std::fmt::Display for CompletionStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "collaboration_status", rename_all = "snake_case")]
pub enum CollaborationStatus {
    Pending,
    Accepted,
    Rejected,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Series {
    pub id: Uuid,
    pub title: String,
    pub summary: Option<String>,
    pub is_multi_author: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct SeriesAuthor {
    pub series_id: Uuid,
    pub user_id: Uuid,
    pub role: String,
    pub position: i32,
    pub status: CollaborationStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Work {
    pub id: Uuid,
    pub title: String,
    pub slug: String,
    pub summary: String,
    pub authors_note: Option<String>,
    pub rating: ContentRating,
    pub language: String,
    pub word_count: i32,
    pub chapter_count: i32,
    pub likes_count: i32,
    pub status: WorkStatus,
    pub completion_status: CompletionStatus,
    pub is_locked: bool,
    pub cover_image_url: Option<String>,
    pub minhash_signature: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct WorkLike {
    pub id: Uuid,
    pub work_id: Uuid,
    pub user_id: Uuid,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct WorkAuthor {
    pub work_id: Uuid,
    pub user_id: Uuid,
    pub is_owner: bool,
    pub status: CollaborationStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Chapter {
    pub id: Uuid,
    pub work_id: Uuid,
    pub sequence_number: i32,
    pub title: String,
    pub s3_blob_path: String,
    pub word_count: i32,
    pub authors_note_before: Option<String>,
    pub authors_note_after: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema, validator::Validate)]
pub struct CreateWorkRequest {
    #[validate(length(
        min = 1,
        max = 255,
        message = "Title must be between 1 and 255 characters"
    ))]
    pub title: String,

    #[validate(length(
        min = 1,
        max = 5000,
        message = "Summary must be between 1 and 5000 characters"
    ))]
    pub summary: String,

    pub authors_note: Option<String>,
    pub rating: ContentRating,
    pub completion_status: Option<CompletionStatus>,
    pub language: Option<String>,

    pub fandom_ids: Vec<Uuid>,
    pub global_tag_ids: Option<Vec<Uuid>>,
    pub character_tags: Option<Vec<String>>,
    pub relation_tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema, validator::Validate)]
pub struct UpdateWorkRequest {
    #[validate(length(
        min = 1,
        max = 255,
        message = "Title must be between 1 and 255 characters"
    ))]
    pub title: String,

    #[validate(length(
        min = 1,
        max = 5000,
        message = "Summary must be between 1 and 5000 characters"
    ))]
    pub summary: String,

    pub authors_note: Option<String>,
    pub rating: ContentRating,
    pub completion_status: CompletionStatus,
    pub status: Option<WorkStatus>,
    pub language: Option<String>,

    pub fandom_ids: Vec<Uuid>,
    pub global_tag_ids: Option<Vec<Uuid>>,
    pub character_tags: Option<Vec<String>>,
    pub relation_tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema, validator::Validate)]
pub struct CreateChapterRequest {
    #[validate(length(
        min = 1,
        max = 255,
        message = "Chapter title must be between 1 and 255 characters"
    ))]
    pub title: String,

    #[validate(length(min = 1, message = "Chapter content cannot be empty"))]
    pub content: String,

    pub authors_note_before: Option<String>,
    pub authors_note_after: Option<String>,
    pub publish: Option<bool>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema, validator::Validate)]
pub struct UpdateChapterRequest {
    #[validate(length(
        min = 1,
        max = 255,
        message = "Chapter title must be between 1 and 255 characters"
    ))]
    pub title: String,

    #[validate(length(min = 1, message = "Chapter content cannot be empty"))]
    pub content: String,

    pub authors_note_before: Option<String>,
    pub authors_note_after: Option<String>,
    pub publish: Option<bool>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ChapterDetailsResponse {
    pub id: Uuid,
    pub work_id: Uuid,
    pub sequence_number: i32,
    pub title: String,
    pub content_html: String,
    pub word_count: i32,
    pub authors_note_before: Option<String>,
    pub authors_note_after: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_content_rating_attributes() {
        assert_eq!(ContentRating::General.typical_age_range(), "all");
        assert_eq!(ContentRating::Teen.typical_age_range(), "13-17");
        assert_eq!(ContentRating::Mature.typical_age_range(), "18+");
        assert_eq!(ContentRating::Explicit.typical_age_range(), "18+");

        assert_eq!(
            ContentRating::General.schema_content_rating(),
            "General Audiences"
        );
        assert_eq!(ContentRating::Teen.schema_content_rating(), "Teen And Up");
        assert_eq!(ContentRating::Mature.schema_content_rating(), "Mature");
        assert_eq!(ContentRating::Explicit.schema_content_rating(), "Explicit");

        assert!(!ContentRating::General.is_adult());
        assert!(!ContentRating::Teen.is_adult());
        assert!(ContentRating::Mature.is_adult());
        assert!(ContentRating::Explicit.is_adult());
    }
}
