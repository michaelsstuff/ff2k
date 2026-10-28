use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Type;
use uuid::Uuid;
use validator::Validate;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "report_target", rename_all = "snake_case")]
pub enum ReportTarget {
    Work,
    Chapter,
    Comment,
    User,
}

impl ReportTarget {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReportTarget::Work => "work",
            ReportTarget::Chapter => "chapter",
            ReportTarget::Comment => "comment",
            ReportTarget::User => "user",
        }
    }
}

impl std::fmt::Display for ReportTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl std::str::FromStr for ReportTarget {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "work" => Ok(ReportTarget::Work),
            "chapter" => Ok(ReportTarget::Chapter),
            "comment" => Ok(ReportTarget::Comment),
            "user" | "profile" => Ok(ReportTarget::User),
            _ => Err(format!("Unknown report target: {}", s)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "report_category", rename_all = "snake_case")]
pub enum ReportCategory {
    Spam,
    Plagiarism,
    Harassment,
    RatingViolation,
    Other,
}

impl ReportCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReportCategory::Spam => "spam",
            ReportCategory::Plagiarism => "plagiarism",
            ReportCategory::Harassment => "harassment",
            ReportCategory::RatingViolation => "rating_violation",
            ReportCategory::Other => "other",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            ReportCategory::Spam => "Spam",
            ReportCategory::Plagiarism => "Plagiarism",
            ReportCategory::Harassment => "Harassment",
            ReportCategory::RatingViolation => "Rating Violation",
            ReportCategory::Other => "Other",
        }
    }
}

impl std::fmt::Display for ReportCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl std::str::FromStr for ReportCategory {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "spam" => Ok(ReportCategory::Spam),
            "plagiarism" => Ok(ReportCategory::Plagiarism),
            "harassment" => Ok(ReportCategory::Harassment),
            "rating_violation" | "rating violation" | "rating" => {
                Ok(ReportCategory::RatingViolation)
            }
            "other" => Ok(ReportCategory::Other),
            _ => Err(format!("Unknown report category: {}", s)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "user_report_status", rename_all = "snake_case")]
pub enum UserReportStatus {
    Open,
    Resolved,
    Dismissed,
}

impl UserReportStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            UserReportStatus::Open => "open",
            UserReportStatus::Resolved => "resolved",
            UserReportStatus::Dismissed => "dismissed",
        }
    }
}

impl std::fmt::Display for UserReportStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl std::str::FromStr for UserReportStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "open" => Ok(UserReportStatus::Open),
            "resolved" => Ok(UserReportStatus::Resolved),
            "dismissed" => Ok(UserReportStatus::Dismissed),
            _ => Err(format!("Unknown user report status: {}", s)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct UserReport {
    pub id: Uuid,
    pub reporter_id: Uuid,
    pub target_type: ReportTarget,
    pub target_entity_id: Uuid,
    pub category: ReportCategory,
    pub details: Option<String>,
    pub content_snapshot: String,
    pub status: UserReportStatus,
    pub external_ticket_id: Option<String>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, utoipa::ToSchema)]
pub struct CreateUserReportRequest {
    pub target_type: ReportTarget,
    pub target_entity_id: Uuid,
    pub category: ReportCategory,
    #[validate(length(max = 2000, message = "Report details cannot exceed 2000 characters"))]
    pub details: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct UserReportResponse {
    pub id: Uuid,
    pub reporter_id: Uuid,
    pub target_type: ReportTarget,
    pub target_entity_id: Uuid,
    pub category: ReportCategory,
    pub details: Option<String>,
    pub status: UserReportStatus,
    pub external_ticket_id: Option<String>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl From<UserReport> for UserReportResponse {
    fn from(r: UserReport) -> Self {
        Self {
            id: r.id,
            reporter_id: r.reporter_id,
            target_type: r.target_type,
            target_entity_id: r.target_entity_id,
            category: r.category,
            details: r.details,
            status: r.status,
            external_ticket_id: r.external_ticket_id,
            resolved_at: r.resolved_at,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct UserReportListResponse {
    pub items: Vec<UserReportResponse>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "moderation_action_type", rename_all = "snake_case")]
pub enum ModerationActionType {
    DismissReport,
    QuarantineWork,
    BanUser,
    BanAndNukeUser,
    UnbanUser,
    RoleChange,
}

impl ModerationActionType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModerationActionType::DismissReport => "dismiss_report",
            ModerationActionType::QuarantineWork => "quarantine_work",
            ModerationActionType::BanUser => "ban_user",
            ModerationActionType::BanAndNukeUser => "ban_and_nuke_user",
            ModerationActionType::UnbanUser => "unban_user",
            ModerationActionType::RoleChange => "role_change",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            ModerationActionType::DismissReport => "Dismiss Report",
            ModerationActionType::QuarantineWork => "Quarantine Content",
            ModerationActionType::BanUser => "Ban User",
            ModerationActionType::BanAndNukeUser => "Ban & Nuke User",
            ModerationActionType::UnbanUser => "Unban User",
            ModerationActionType::RoleChange => "Role Change",
        }
    }
}

impl std::fmt::Display for ModerationActionType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl std::str::FromStr for ModerationActionType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "dismiss_report" | "dismiss" => Ok(ModerationActionType::DismissReport),
            "quarantine_work" | "quarantine_content" | "quarantine" => {
                Ok(ModerationActionType::QuarantineWork)
            }
            "ban_user" | "ban" => Ok(ModerationActionType::BanUser),
            "ban_and_nuke_user" | "ban_and_nuke" | "ban_nuke" | "nuke" => {
                Ok(ModerationActionType::BanAndNukeUser)
            }
            "unban_user" | "unban" => Ok(ModerationActionType::UnbanUser),
            "role_change" | "role" => Ok(ModerationActionType::RoleChange),
            _ => Err(format!("Unknown moderation action type: {}", s)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ModerationAuditLog {
    pub id: Uuid,
    pub actor_id: Uuid,
    pub target_user_id: Option<Uuid>,
    pub target_entity_id: Option<Uuid>,
    pub action_type: ModerationActionType,
    pub reason: String,
    pub ticket_reference: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ModerationAuditLogEntry {
    pub id: Uuid,
    pub actor_id: Uuid,
    pub actor_username: String,
    pub actor_email: Option<String>,
    pub target_user_id: Option<Uuid>,
    pub target_username: Option<String>,
    pub target_entity_id: Option<Uuid>,
    pub target_entity_label: Option<String>,
    pub action_type: ModerationActionType,
    pub reason: String,
    pub ticket_reference: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[sqlx(type_name = "report_status", rename_all = "snake_case")]
pub enum ReportStatus {
    Pending,
    Investigating,
    Resolved,
    Dismissed,
}

impl ReportStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReportStatus::Pending => "pending",
            ReportStatus::Investigating => "investigating",
            ReportStatus::Resolved => "resolved",
            ReportStatus::Dismissed => "dismissed",
        }
    }
}

impl std::fmt::Display for ReportStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl std::str::FromStr for ReportStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "pending" => Ok(ReportStatus::Pending),
            "investigating" => Ok(ReportStatus::Investigating),
            "resolved" => Ok(ReportStatus::Resolved),
            "dismissed" => Ok(ReportStatus::Dismissed),
            _ => Err(format!("Unknown report status: {}", s)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ModerationReport {
    pub id: Uuid,
    pub reporter_id: Option<Uuid>,
    pub target_type: ReportTarget,
    pub target_id: Uuid,
    pub reason: String,
    pub status: ReportStatus,
    pub moderator_notes: Option<String>,
    pub resolved_by: Option<Uuid>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct PlagiarismMatch {
    pub id: Uuid,
    pub work_id: Uuid,
    pub matched_work_id: Uuid,
    pub similarity_score: f32,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn test_moderation_enums_parsing_and_display() {
        assert_eq!(ReportTarget::from_str("work").unwrap(), ReportTarget::Work);
        assert_eq!(
            ReportTarget::from_str("profile").unwrap(),
            ReportTarget::User
        );
        assert_eq!(ReportTarget::Chapter.to_string(), "chapter");

        assert_eq!(
            ReportCategory::from_str("rating_violation").unwrap(),
            ReportCategory::RatingViolation
        );
        assert_eq!(
            ReportCategory::RatingViolation.display_label(),
            "Rating Violation"
        );
        assert_eq!(ReportCategory::Spam.to_string(), "spam");

        assert_eq!(
            UserReportStatus::from_str("open").unwrap(),
            UserReportStatus::Open
        );
        assert_eq!(
            UserReportStatus::from_str("dismissed").unwrap(),
            UserReportStatus::Dismissed
        );

        assert_eq!(
            ModerationActionType::from_str("quarantine_work").unwrap(),
            ModerationActionType::QuarantineWork
        );
        assert_eq!(
            ModerationActionType::from_str("ban_user").unwrap(),
            ModerationActionType::BanUser
        );
        assert_eq!(ModerationActionType::BanUser.display_label(), "Ban User");
        assert_eq!(
            ModerationActionType::from_str("ban_and_nuke_user").unwrap(),
            ModerationActionType::BanAndNukeUser
        );
        assert_eq!(
            ModerationActionType::BanAndNukeUser.display_label(),
            "Ban & Nuke User"
        );
        assert_eq!(
            ModerationActionType::from_str("unban_user").unwrap(),
            ModerationActionType::UnbanUser
        );
        assert_eq!(
            ModerationActionType::RoleChange.display_label(),
            "Role Change"
        );
    }
}
