use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Curated Mood / Vibe vocabulary (key, display label, icon).
pub const CURATED_MOODS: &[(&str, &str, &str)] = &[
    ("cozy", "Cozy & Comforting", "☕"),
    ("emotional", "Emotional & Bittersweet", "💧"),
    ("dark", "Dark & Gritty", "🌑"),
    ("tense", "Tense & Suspenseful", "⚡"),
    ("humorous", "Humorous & Lighthearted", "😄"),
    ("mysterious", "Mysterious & Atmospheric", "🔍"),
    ("reflective", "Reflective & Introspective", "🌙"),
    ("adventurous", "Adventurous & Epic", "🧭"),
    ("romantic", "Romantic & Intimate", "💕"),
    ("action", "High-Action & Kinetic", "🔥"),
];

/// Curated Pacing vocabulary (key, display label).
pub const CURATED_PACING: &[(&str, &str)] = &[
    ("slow", "Slow & Meditative"),
    ("medium", "Balanced Pacing"),
    ("fast", "Fast & Brisk"),
];

/// Curated Focus vocabulary (key, display label).
pub const CURATED_FOCUS: &[(&str, &str)] = &[
    ("character", "Character Study"),
    ("balanced", "Character & Plot"),
    ("plot", "Plot-Driven"),
];

pub fn is_valid_mood(key: &str) -> bool {
    CURATED_MOODS.iter().any(|(k, _, _)| *k == key)
}

pub fn is_valid_pacing(key: &str) -> bool {
    CURATED_PACING.iter().any(|(k, _)| *k == key)
}

pub fn is_valid_focus(key: &str) -> bool {
    CURATED_FOCUS.iter().any(|(k, _)| *k == key)
}

pub fn mood_display(key: &str) -> Option<(&'static str, &'static str)> {
    CURATED_MOODS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, label, icon)| (*label, *icon))
}

pub fn pacing_label(key: &str) -> Option<&'static str> {
    CURATED_PACING
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, label)| *label)
}

pub fn focus_label(key: &str) -> Option<&'static str> {
    CURATED_FOCUS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, label)| *label)
}

/// Fandom-grounded pivot modes for "More Like This".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum RecommendationMode {
    /// Stay within the source work's fandom(s) — default for fanfiction communities.
    #[default]
    SameFandom,
    /// Include same-fandom works plus crossovers that share at least one fandom.
    WithCrossovers,
    /// Show only crossover works (2+ fandoms) that bridge from at least one of this work's fandoms.
    CrossoversOnly,
}

impl RecommendationMode {
    pub fn from_str_loose(s: Option<&str>) -> Self {
        match s.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("with_crossovers") | Some("crossovers_included") => Self::WithCrossovers,
            Some("crossovers_only") | Some("crossovers") => Self::CrossoversOnly,
            _ => Self::SameFandom,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SameFandom => "same_fandom",
            Self::WithCrossovers => "with_crossovers",
            Self::CrossoversOnly => "crossovers_only",
        }
    }
}

/// Phase 3 Scoped Co-Completion PMI gate mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PmiGateMode {
    /// Runs & computes edges for Admin Shadow Diagnostics, but contributes 0.0 weight to live ranking.
    Shadow,
    /// Automatically blends up to 20% PMI with per-edge Bayesian shrinkage once statistical thresholds pass.
    Auto,
    /// Disables PMI computation & blending entirely.
    Disabled,
}

impl PmiGateMode {
    pub fn from_db(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Self::Auto,
            "disabled" => Self::Disabled,
            _ => Self::Shadow,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Shadow => "shadow",
            Self::Auto => "auto",
            Self::Disabled => "disabled",
        }
    }
}

/// Global readiness thresholds required before Phase 3 PMI can self-activate in `auto` mode.
pub const PMI_MIN_ELIGIBLE_READERS: i32 = 100;
pub const PMI_MIN_QUALIFIED_EDGES: i32 = 200;
pub const PMI_MIN_CATALOG_COVERAGE: f64 = 0.15;
pub const PMI_MAX_WEIGHT: f64 = 0.20;
pub const PMI_SHRINKAGE_READERS: f64 = 15.0;

/// Active vs. stale reading split in days (readers inactive >= 14 days get gentle resume cues).
pub const STALE_READING_DAYS: i64 = 14;

/// Aggregated public vibe tally item (never tied to any individual user).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct VibeTallyItem {
    pub dimension: String,
    pub key: String,
    pub label: String,
    pub icon: String,
    pub vote_count: i32,
}

/// Public taste summary for a work (author-declared + aggregated anonymous reader impressions).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, Default)]
pub struct WorkVibeSummary {
    pub author_moods: Vec<String>,
    pub author_pacing: Option<String>,
    pub author_focus: Option<String>,
    pub top_reader_moods: Vec<VibeTallyItem>,
    pub total_vibe_votes: i64,
    pub viewer_has_voted: bool,
    pub has_semantic_embedding: bool,
}

/// Request payload for optional, cryptographically anonymous reader vibe voting.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct SubmitVibeVoteRequest {
    #[serde(default)]
    pub moods: Vec<String>,
    #[serde(default)]
    pub pacing: Option<String>,
    #[serde(default)]
    pub focus: Option<String>,
}

/// Response from submitting an anonymous vibe impression.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SubmitVibeVoteResponse {
    pub accepted: bool,
    pub already_voted: bool,
    pub message: String,
}

/// A single recommended work with explainable reasons and optional stale-reading resume cue.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RecommendationItem {
    pub work_id: Uuid,
    pub slug: String,
    pub title: String,
    pub author_username: String,
    pub summary: String,
    pub rating: String,
    pub completion_status: String,
    pub language: String,
    pub word_count: i32,
    pub chapter_count: i32,
    pub likes_count: i32,
    pub views_count: i64,
    pub fandoms: Vec<String>,
    pub primary_tags: Vec<String>,
    pub mood_badges: Vec<String>,
    pub score: f64,
    pub pmi_contribution: f64,
    pub reasons: Vec<String>,
    pub stale_resume_chapter: Option<i32>,
    pub stale_days_ago: Option<i64>,
}

/// Response payload for `GET /api/v1/works/:work_id/recommendations`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WorkRecommendationsResponse {
    pub source_work_id: Uuid,
    pub mode: RecommendationMode,
    pub pmi_active: bool,
    pub items: Vec<RecommendationItem>,
}

/// A stale paused story that the user started >= 14 days ago and may have forgotten.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct StaleReadingReminder {
    pub work_id: Uuid,
    pub slug: String,
    pub title: String,
    pub author_username: String,
    pub fandoms: Vec<String>,
    pub last_chapter_number: i32,
    pub total_chapters: i32,
    pub days_since_read: i64,
}

/// A taste-cluster shelf inside the personalized "For You" tab.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ForYouShelf {
    pub cluster_title: String,
    pub cluster_subtitle: String,
    pub anchor_work_title: String,
    pub anchor_work_slug: String,
    pub items: Vec<RecommendationItem>,
}

/// Personalized "For You" response combining multi-cluster taste shelves and stale reminders.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ForYouResponse {
    pub stale_reminders: Vec<StaleReadingReminder>,
    pub shelves: Vec<ForYouShelf>,
}

/// Live status of the Phase 3 Shadow PMI self-activating statistical gate.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RecommendationEngineStatusDto {
    pub pmi_gate_mode: String,
    pub pmi_effectively_active: bool,
    pub eligible_readers_count: i32,
    pub eligible_readers_target: i32,
    pub qualified_edges_count: i32,
    pub qualified_edges_target: i32,
    pub catalog_coverage_ratio: f64,
    pub catalog_coverage_target: f64,
    pub is_statistically_ready: bool,
    pub last_computed_at: Option<DateTime<Utc>>,
    pub embedded_works_count: i64,
    pub total_published_works_count: i64,
    pub embedding_model: String,
}
