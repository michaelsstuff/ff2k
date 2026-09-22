use super::tag::FandomTag;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Type;
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, ToSchema, Default)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "user_reading_state", rename_all = "snake_case")]
pub enum UserReadingState {
    #[default]
    Reading,
    CaughtUpInProgress,
    Completed,
    CaughtUpAbandoned,
}

impl UserReadingState {
    pub fn display_label(&self) -> &'static str {
        match self {
            UserReadingState::Reading => "Currently Reading",
            UserReadingState::CaughtUpInProgress => "Caught Up · Expect Updates Soon",
            UserReadingState::Completed => "Completed",
            UserReadingState::CaughtUpAbandoned => "Caught Up · Abandoned",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            UserReadingState::Reading => "Reading",
            UserReadingState::CaughtUpInProgress => "Caught Up",
            UserReadingState::Completed => "Completed",
            UserReadingState::CaughtUpAbandoned => "Abandoned",
        }
    }

    pub fn badge_class(&self) -> &'static str {
        match self {
            UserReadingState::Reading => "badge-in-progress",
            UserReadingState::CaughtUpInProgress => "badge-complete",
            UserReadingState::Completed => "badge-complete",
            UserReadingState::CaughtUpAbandoned => "badge-abandoned",
        }
    }

    pub fn is_caught_up(&self) -> bool {
        matches!(
            self,
            UserReadingState::CaughtUpInProgress
                | UserReadingState::Completed
                | UserReadingState::CaughtUpAbandoned
        )
    }
}

impl std::fmt::Display for UserReadingState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.display_label())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct UserChapterProgress {
    pub id: Uuid,
    pub user_id: Uuid,
    pub work_id: Uuid,
    pub chapter_id: Uuid,
    pub sequence_number: i32,
    pub progress_percent: f64,
    pub is_completed: bool,
    pub time_spent_seconds: i32,
    pub last_read_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct UserWorkProgress {
    pub id: Uuid,
    pub user_id: Uuid,
    pub work_id: Uuid,
    pub last_read_chapter_id: Option<Uuid>,
    pub last_read_chapter_sequence: i32,
    pub chapter_progress_percent: f64,
    pub work_progress_percent: f64,
    pub reading_state: UserReadingState,
    pub last_read_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReadingTimeEstimate {
    pub total_minutes: i32,
    pub remaining_minutes: i32,
    pub formatted_total: String,
    pub formatted_remaining: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WorkProgressResponse {
    pub work_id: Uuid,
    pub last_read_chapter_id: Option<Uuid>,
    pub last_read_chapter_sequence: i32,
    pub chapter_progress_percent: f64,
    pub work_progress_percent: f64,
    pub reading_state: UserReadingState,
    pub reading_state_label: String,
    pub chapter_estimate: ReadingTimeEstimate,
    pub work_estimate: ReadingTimeEstimate,
    pub last_read_at: DateTime<Utc>,
}

impl WorkProgressResponse {
    pub fn work_progress_percent_int(&self) -> i64 {
        self.work_progress_percent as i64
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReadingHistoryItem {
    pub work_id: Uuid,
    pub title: String,
    pub slug: String,
    pub summary: String,
    pub authors: Vec<String>,
    pub fandoms: Vec<FandomTag>,
    pub rating: String,
    pub rating_class: String,
    pub completion_status_label: String,
    pub completion_status_class: String,
    pub last_read_chapter_sequence: i32,
    pub total_chapters: i32,
    pub chapter_progress_percent: f64,
    pub work_progress_percent: f64,
    pub reading_state: UserReadingState,
    pub reading_state_label: String,
    pub reading_state_badge_class: String,
    pub remaining_minutes: i32,
    pub formatted_remaining: String,
    pub last_read_at: DateTime<Utc>,
}

impl ReadingHistoryItem {
    pub fn progress_percent_int(&self) -> i64 {
        self.work_progress_percent as i64
    }
}

#[derive(Debug, Clone, Deserialize, Validate, ToSchema)]
pub struct UpdateReadingProgressRequest {
    #[validate(range(
        min = 0.0,
        max = 100.0,
        message = "Progress percent must be between 0 and 100"
    ))]
    pub progress_percent: f64,
    pub is_completed: Option<bool>,
    pub time_spent_seconds: Option<i32>,
}

/// Calculates estimated reading time in minutes for a given word count and reading speed (WPM).
pub fn calculate_reading_time_minutes(word_count: i32, wpm: i32) -> i32 {
    let speed = wpm.max(50);
    if word_count <= 0 {
        return 1;
    }
    ((word_count as f64) / (speed as f64)).ceil() as i32
}

/// Calculates estimated remaining reading time in minutes.
pub fn calculate_remaining_time_minutes(word_count: i32, progress_fraction: f64, wpm: i32) -> i32 {
    let speed = wpm.max(50);
    if word_count <= 0 {
        return 0;
    }
    let fraction = progress_fraction.clamp(0.0, 1.0);
    let remaining_words = ((word_count as f64) * (1.0 - fraction)).max(0.0);
    (remaining_words / (speed as f64)).ceil() as i32
}

/// Formats minutes into human-friendly reading time string (e.g. "5 min read", "1 hr 15 min read").
pub fn format_reading_time(minutes: i32) -> String {
    if minutes <= 1 {
        "< 1 min read".to_string()
    } else if minutes < 60 {
        format!("{} min read", minutes)
    } else {
        let hours = minutes / 60;
        let mins = minutes % 60;
        if mins == 0 {
            format!("{} hr read", hours)
        } else {
            format!("{} hr {} min read", hours, mins)
        }
    }
}

/// Formats remaining reading time into human-friendly string (e.g. "5 min left", "1 hr 15 min left").
pub fn format_remaining_time(minutes: i32) -> String {
    if minutes <= 0 {
        "Finished".to_string()
    } else if minutes <= 1 {
        "< 1 min left".to_string()
    } else if minutes < 60 {
        format!("{} min left", minutes)
    } else {
        let hours = minutes / 60;
        let mins = minutes % 60;
        if mins == 0 {
            format!("{} hr left", hours)
        } else {
            format!("{} hr {} min left", hours, mins)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_reading_time_estimation() {
        assert_eq!(calculate_reading_time_minutes(200, 200), 1);
        assert_eq!(calculate_reading_time_minutes(500, 200), 3);
        assert_eq!(calculate_reading_time_minutes(10000, 200), 50);
    }

    #[test]
    fn test_remaining_time_estimation() {
        assert_eq!(calculate_remaining_time_minutes(1000, 0.5, 200), 3);
        assert_eq!(calculate_remaining_time_minutes(1000, 1.0, 200), 0);
    }

    #[test]
    fn test_format_reading_time() {
        assert_eq!(format_reading_time(1), "< 1 min read");
        assert_eq!(format_reading_time(15), "15 min read");
        assert_eq!(format_reading_time(60), "1 hr read");
        assert_eq!(format_reading_time(75), "1 hr 15 min read");
    }

    #[test]
    fn test_format_remaining_time() {
        assert_eq!(format_remaining_time(0), "Finished");
        assert_eq!(format_remaining_time(1), "< 1 min left");
        assert_eq!(format_remaining_time(25), "25 min left");
        assert_eq!(format_remaining_time(90), "1 hr 30 min left");
    }
}
