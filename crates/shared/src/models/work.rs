use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Type;
use uuid::Uuid;

/// Official RTA (Restricted To Adults) label recognized by Google SafeSearch and parental filters.
pub const RTA_RATING_LABEL: &str = "RTA-5042-1996-1400-1577-RTA";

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

    /// Machine-readable rating value for HTML `<meta name="rating">` and HTTP `Rating:` headers.
    ///
    /// - `Explicit` emits the official RTA adult label (`RTA-5042-1996-1400-1577-RTA`) for SafeSearch and parental filters.
    /// - `Mature` emits `"mature"` (R-rated themes/violence without falsely labeling non-explicit stories as pornography).
    /// - `General` and `Teen` return `None` so safe pages remain completely unflagged.
    pub fn filter_rating_value(&self) -> Option<&'static str> {
        match self {
            ContentRating::General | ContentRating::Teen => None,
            ContentRating::Mature => Some("mature"),
            ContentRating::Explicit => Some(RTA_RATING_LABEL),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkSortOrder {
    #[default]
    #[serde(alias = "updated", alias = "date_updated", alias = "latest")]
    DateUpdated,
    #[serde(alias = "highest_rated", alias = "bayesian", alias = "rating")]
    HighestRated,
    #[serde(alias = "most_popular", alias = "popular", alias = "likes")]
    MostPopular,
    #[serde(alias = "most_read", alias = "views", alias = "reads")]
    MostRead,
    #[serde(alias = "relevance", alias = "best_match")]
    Relevance,
}

impl WorkSortOrder {
    pub fn as_str(&self) -> &'static str {
        match self {
            WorkSortOrder::DateUpdated => "date_updated",
            WorkSortOrder::HighestRated => "highest_rated",
            WorkSortOrder::MostPopular => "most_popular",
            WorkSortOrder::MostRead => "most_read",
            WorkSortOrder::Relevance => "relevance",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            WorkSortOrder::DateUpdated => "Date Updated",
            WorkSortOrder::HighestRated => "Highest Rated",
            WorkSortOrder::MostPopular => "Most Popular",
            WorkSortOrder::MostRead => "Most Read",
            WorkSortOrder::Relevance => "Best Match",
        }
    }
}

impl std::str::FromStr for WorkSortOrder {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "highest_rated" | "bayesian" | "rating" => Ok(WorkSortOrder::HighestRated),
            "most_popular" | "popular" | "likes" => Ok(WorkSortOrder::MostPopular),
            "most_read" | "views" | "reads" => Ok(WorkSortOrder::MostRead),
            "relevance" | "best_match" => Ok(WorkSortOrder::Relevance),
            _ => Ok(WorkSortOrder::DateUpdated),
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema, Default,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "work_export_status", rename_all = "snake_case")]
pub enum WorkExportState {
    #[default]
    Uncompiled,
    Processing,
    Ready,
    Failed,
    Stale,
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
    pub views_count: i32,
    pub bayesian_score: f64,
    pub status: WorkStatus,
    pub completion_status: CompletionStatus,
    pub is_locked: bool,
    pub cover_image_url: Option<String>,
    pub minhash_signature: Option<String>,
    #[sqlx(default)]
    pub export_status: WorkExportState,
    #[sqlx(default)]
    pub export_failure_reason: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engagement_token: Option<String>,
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

    #[test]
    fn test_work_sort_order_defaults_and_parsing() {
        use std::str::FromStr;

        assert_eq!(WorkSortOrder::default(), WorkSortOrder::DateUpdated);
        assert_eq!(
            WorkSortOrder::from_str("highest_rated").unwrap(),
            WorkSortOrder::HighestRated
        );
        assert_eq!(
            WorkSortOrder::from_str("bayesian").unwrap(),
            WorkSortOrder::HighestRated
        );
        assert_eq!(
            WorkSortOrder::from_str("most_popular").unwrap(),
            WorkSortOrder::MostPopular
        );
        assert_eq!(
            WorkSortOrder::from_str("likes").unwrap(),
            WorkSortOrder::MostPopular
        );
        assert_eq!(
            WorkSortOrder::from_str("most_read").unwrap(),
            WorkSortOrder::MostRead
        );
        assert_eq!(
            WorkSortOrder::from_str("views").unwrap(),
            WorkSortOrder::MostRead
        );
        assert_eq!(
            WorkSortOrder::from_str("unknown_query").unwrap(),
            WorkSortOrder::DateUpdated
        );
    }

    #[test]
    fn test_content_rating_display_and_css() {
        assert_eq!(ContentRating::General.display_name(), "General Audiences");
        assert_eq!(ContentRating::General.css_class(), "general");

        assert_eq!(ContentRating::Teen.display_name(), "Teen And Up");
        assert_eq!(ContentRating::Teen.css_class(), "teen");

        assert_eq!(ContentRating::Mature.display_name(), "Mature");
        assert_eq!(ContentRating::Mature.css_class(), "mature");

        assert_eq!(ContentRating::Explicit.display_name(), "Explicit (18+)");
        assert_eq!(ContentRating::Explicit.css_class(), "explicit");
    }

    #[test]
    fn test_content_rating_filter_metadata() {
        assert_eq!(ContentRating::General.filter_rating_value(), None);
        assert_eq!(ContentRating::Teen.filter_rating_value(), None);
        assert_eq!(ContentRating::Mature.filter_rating_value(), Some("mature"));
        assert_eq!(
            ContentRating::Explicit.filter_rating_value(),
            Some("RTA-5042-1996-1400-1577-RTA")
        );
    }

    #[test]
    fn test_completion_status_formatting_and_display() {
        assert_eq!(CompletionStatus::default(), CompletionStatus::InProgress);

        assert_eq!(CompletionStatus::InProgress.label(), "In Progress");
        assert_eq!(
            CompletionStatus::InProgress.badge_class(),
            "badge-in-progress"
        );
        assert_eq!(format!("{}", CompletionStatus::InProgress), "In Progress");

        assert_eq!(CompletionStatus::Complete.label(), "Complete");
        assert_eq!(CompletionStatus::Complete.badge_class(), "badge-complete");
        assert_eq!(format!("{}", CompletionStatus::Complete), "Complete");

        assert_eq!(CompletionStatus::Abandoned.label(), "Abandoned");
        assert_eq!(CompletionStatus::Abandoned.badge_class(), "badge-abandoned");
        assert_eq!(format!("{}", CompletionStatus::Abandoned), "Abandoned");
    }

    #[test]
    fn test_work_sort_order_display_and_as_str() {
        assert_eq!(WorkSortOrder::DateUpdated.as_str(), "date_updated");
        assert_eq!(WorkSortOrder::DateUpdated.display_label(), "Date Updated");

        assert_eq!(WorkSortOrder::HighestRated.as_str(), "highest_rated");
        assert_eq!(WorkSortOrder::HighestRated.display_label(), "Highest Rated");

        assert_eq!(WorkSortOrder::MostPopular.as_str(), "most_popular");
        assert_eq!(WorkSortOrder::MostPopular.display_label(), "Most Popular");

        assert_eq!(WorkSortOrder::MostRead.as_str(), "most_read");
        assert_eq!(WorkSortOrder::MostRead.display_label(), "Most Read");
    }

    #[test]
    fn test_create_work_and_chapter_validation() {
        use validator::Validate;

        let valid_chapter = CreateChapterRequest {
            title: "Chapter 1: The Beginning".into(),
            content: "<p>Once upon a time in a galaxy far away...</p>".into(),
            authors_note_before: None,
            authors_note_after: None,
            publish: Some(true),
        };
        assert!(valid_chapter.validate().is_ok());

        let invalid_empty_title_chapter = CreateChapterRequest {
            title: "".into(),
            content: "Content".into(),
            authors_note_before: None,
            authors_note_after: None,
            publish: None,
        };
        assert!(invalid_empty_title_chapter.validate().is_err());

        let invalid_empty_content_chapter = CreateChapterRequest {
            title: "Title".into(),
            content: "".into(),
            authors_note_before: None,
            authors_note_after: None,
            publish: None,
        };
        assert!(invalid_empty_content_chapter.validate().is_err());

        let valid_work = CreateWorkRequest {
            title: "My Epic Journey".into(),
            summary: "An adventurous tale.".into(),
            authors_note: None,
            rating: ContentRating::Teen,
            completion_status: Some(CompletionStatus::InProgress),
            language: Some("en".into()),
            fandom_ids: vec![Uuid::new_v4()],
            global_tag_ids: None,
            character_tags: None,
            relation_tags: None,
        };
        assert!(valid_work.validate().is_ok());

        let invalid_work_title = CreateWorkRequest {
            title: "".into(),
            summary: "An adventurous tale.".into(),
            authors_note: None,
            rating: ContentRating::General,
            completion_status: None,
            language: None,
            fandom_ids: vec![Uuid::new_v4()],
            global_tag_ids: None,
            character_tags: None,
            relation_tags: None,
        };
        assert!(invalid_work_title.validate().is_err());

        let invalid_work_long_summary = CreateWorkRequest {
            title: "Valid Work Title".into(),
            summary: "x".repeat(5001),
            authors_note: None,
            rating: ContentRating::General,
            completion_status: None,
            language: None,
            fandom_ids: vec![Uuid::new_v4()],
            global_tag_ids: None,
            character_tags: None,
            relation_tags: None,
        };
        assert!(invalid_work_long_summary.validate().is_err());

        let valid_update_chapter = UpdateChapterRequest {
            title: "Updated Chapter".into(),
            content: "Updated content".into(),
            authors_note_before: None,
            authors_note_after: None,
            publish: Some(true),
        };
        assert!(valid_update_chapter.validate().is_ok());

        let invalid_update_chapter = UpdateChapterRequest {
            title: "".into(),
            content: "".into(),
            authors_note_before: None,
            authors_note_after: None,
            publish: None,
        };
        assert!(invalid_update_chapter.validate().is_err());
    }
}
