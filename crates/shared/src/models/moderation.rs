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
    #[sqlx(default)]
    pub plagiarism_source_work_id: Option<Uuid>,
    #[sqlx(default)]
    pub plagiarism_source_url: Option<String>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct AdminUserReportEntry {
    pub id: Uuid,
    pub reporter_id: Uuid,
    pub reporter_username: String,
    pub reporter_email: Option<String>,
    pub target_type: ReportTarget,
    pub target_entity_id: Uuid,
    pub target_entity_label: Option<String>,
    pub category: ReportCategory,
    pub details: Option<String>,
    pub plagiarism_source_url: Option<String>,
    pub content_snapshot: String,
    pub status: UserReportStatus,
    pub external_ticket_id: Option<String>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Validate, utoipa::ToSchema)]
pub struct CreateUserReportRequest {
    pub target_type: ReportTarget,
    pub target_entity_id: Uuid,
    pub category: ReportCategory,
    #[validate(length(max = 2000, message = "Report details cannot exceed 2000 characters"))]
    pub details: Option<String>,
    #[serde(default)]
    pub plagiarism_source_work_id: Option<Uuid>,
    #[serde(default)]
    #[validate(length(
        max = 2048,
        message = "Plagiarism source URL cannot exceed 2048 characters"
    ))]
    pub plagiarism_source_url: Option<String>,
    #[serde(default, alias = "cf-turnstile-response")]
    pub cf_turnstile_response: Option<String>,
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
    pub plagiarism_source_work_id: Option<Uuid>,
    pub plagiarism_source_url: Option<String>,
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
            plagiarism_source_work_id: r.plagiarism_source_work_id,
            plagiarism_source_url: r.plagiarism_source_url,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReporterRiskLevel {
    Trusted,
    Neutral,
    Watchlist,
    AbuseSuspect,
}

impl ReporterRiskLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReporterRiskLevel::Trusted => "trusted",
            ReporterRiskLevel::Neutral => "neutral",
            ReporterRiskLevel::Watchlist => "watchlist",
            ReporterRiskLevel::AbuseSuspect => "abuse_suspect",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            ReporterRiskLevel::Trusted => "Trusted",
            ReporterRiskLevel::Neutral => "Neutral",
            ReporterRiskLevel::Watchlist => "Watchlist",
            ReporterRiskLevel::AbuseSuspect => "Abuse Suspect",
        }
    }
}

impl std::fmt::Display for ReporterRiskLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Staff-only reporter credibility and abuse telemetry summary.
/// Never exposed to end-user APIs or public templates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReporterHistorySummary {
    pub reporter_id: Uuid,
    pub reporter_username: String,
    pub total_reports: i64,
    pub open_reports: i64,
    pub resolved_reports: i64,
    pub dismissed_reports: i64,
    pub reports_last_24h: i64,
    pub reports_last_7d: i64,
    pub false_claim_rate_percent: f32,
    pub trust_score: u8,
    pub risk_level: ReporterRiskLevel,
}

impl ReporterHistorySummary {
    #[allow(clippy::too_many_arguments)]
    pub fn compute(
        reporter_id: Uuid,
        reporter_username: String,
        total_reports: i64,
        open_reports: i64,
        resolved_reports: i64,
        dismissed_reports: i64,
        reports_last_24h: i64,
        reports_last_7d: i64,
    ) -> Self {
        let resolved_non_neg = resolved_reports.max(0) as f32;
        let dismissed_non_neg = dismissed_reports.max(0) as f32;
        let closed = resolved_non_neg + dismissed_non_neg;

        let false_claim_rate_percent = if closed > 0.0 {
            ((dismissed_non_neg / closed) * 1000.0).round() / 10.0
        } else {
            0.0
        };

        // Laplace/Bayesian-smoothed base trust score (0..=100), centered at 50 for new users
        let base_score = ((resolved_non_neg + 2.0) / (closed + 4.0)) * 100.0;

        // Burst penalty if a user floods >5 reports within 24 hours
        let burst_excess = (reports_last_24h - 5).max(0) as f32;
        let burst_penalty = (burst_excess * 3.0).min(60.0);

        let raw_score = (base_score - burst_penalty).round().clamp(0.0, 100.0);
        let trust_score = raw_score as u8;

        let risk_level = if (dismissed_reports >= 5 && false_claim_rate_percent >= 70.0)
            || reports_last_24h >= 15
            || (total_reports >= 20 && trust_score < 20)
        {
            ReporterRiskLevel::AbuseSuspect
        } else if (dismissed_reports >= 3 && false_claim_rate_percent >= 50.0)
            || reports_last_24h >= 5
            || trust_score < 35
        {
            ReporterRiskLevel::Watchlist
        } else if resolved_reports >= 3 && false_claim_rate_percent < 20.0 && trust_score >= 70 {
            ReporterRiskLevel::Trusted
        } else {
            ReporterRiskLevel::Neutral
        };

        Self {
            reporter_id,
            reporter_username,
            total_reports,
            open_reports,
            resolved_reports,
            dismissed_reports,
            reports_last_24h,
            reports_last_7d,
            false_claim_rate_percent,
            trust_score,
            risk_level,
        }
    }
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

    #[test]
    fn test_reporter_history_summary_credibility_and_abuse_tiers() {
        let uid = Uuid::new_v4();

        // 1. Brand-new user with 0 reports starts at 50/100 Neutral
        let new_user =
            ReporterHistorySummary::compute(uid, "new_reader".to_string(), 0, 0, 0, 0, 0, 0);
        assert_eq!(new_user.trust_score, 50);
        assert_eq!(new_user.risk_level, ReporterRiskLevel::Neutral);
        assert!((new_user.false_claim_rate_percent - 0.0).abs() < f32::EPSILON);

        // 2. Trusted reporter with 8 resolved and 0 dismissed
        let trusted =
            ReporterHistorySummary::compute(uid, "vigilant_fan".to_string(), 8, 0, 8, 0, 1, 2);
        assert!(trusted.trust_score >= 80);
        assert_eq!(trusted.risk_level, ReporterRiskLevel::Trusted);
        assert!((trusted.false_claim_rate_percent - 0.0).abs() < f32::EPSILON);

        // 3. Serial report abuser (e.g., 500th ticket, 490 dismissed, 10 resolved)
        let abuser = ReporterHistorySummary::compute(
            uid,
            "ticket_spammer".to_string(),
            500,
            0,
            10,
            490,
            12,
            80,
        );
        assert!(abuser.trust_score < 10);
        assert_eq!(abuser.risk_level, ReporterRiskLevel::AbuseSuspect);
        assert!((abuser.false_claim_rate_percent - 98.0).abs() < 0.1);

        // 4. High 24h velocity flooder even before reports are closed
        let flooder =
            ReporterHistorySummary::compute(uid, "burst_bot".to_string(), 20, 20, 0, 0, 20, 20);
        assert_eq!(flooder.risk_level, ReporterRiskLevel::AbuseSuspect);
        assert!(flooder.trust_score <= 20);

        // 5. Moderate false-claimant on Watchlist
        let watchlist =
            ReporterHistorySummary::compute(uid, "careless_user".to_string(), 4, 0, 1, 3, 1, 4);
        assert_eq!(watchlist.risk_level, ReporterRiskLevel::Watchlist);
        assert!((watchlist.false_claim_rate_percent - 75.0).abs() < 0.1);
    }
}
