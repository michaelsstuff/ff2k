use crate::{
    services::{
        tag_service,
        work_service::{ListWorksFilter, TagMatchMode},
    },
    state::AppState,
};
use shared::{
    models::{CompletionStatus, ContentRating, Work, WorkSortOrder},
    AppError, AppResult,
};
use sqlx::{PgPool, QueryBuilder, Row};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct SearchWorksResult {
    pub works: Vec<Work>,
    pub total: i64,
}

/// Pluggable search backend abstraction.
///
/// Phase 1 runs `PostgresSearchBackend` backed by `work_search_documents`
/// (GIN-indexed UUID[] arrays + weighted `tsvector` + `pg_trgm`/`unaccent`).
/// Phase 2 can swap in an external engine (e.g. Meilisearch) behind this trait
/// without changing web controllers, API routes, or query-builder UX.
pub trait SearchBackend: Send + Sync {
    fn search_works<'a>(
        &'a self,
        filter: &'a ListWorksFilter,
    ) -> Pin<Box<dyn Future<Output = AppResult<SearchWorksResult>> + Send + 'a>>;

    fn count_works<'a>(
        &'a self,
        filter: &'a ListWorksFilter,
    ) -> Pin<Box<dyn Future<Output = AppResult<i64>> + Send + 'a>>;

    fn refresh_work<'a>(
        &'a self,
        work_id: Uuid,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + 'a>>;
}

/// Phase 1 PostgreSQL search engine implementation using `work_search_documents`
/// (GIN array containment/overlap + weighted `tsvector` + `pg_trgm`).
#[derive(Clone)]
pub struct PostgresSearchBackend {
    db: PgPool,
}

impl PostgresSearchBackend {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }
}

#[derive(Debug, Default)]
struct ResolvedFilters {
    /// If true, at least one mandatory Include rule referenced a nonexistent entity;
    /// callers can short-circuit and immediately return 0 results.
    impossible: bool,
    fandom_id: Option<Uuid>,
    inc_fandom_ids: Vec<Uuid>,
    exc_fandom_ids: Vec<Uuid>,
    fandom_mode: TagMatchMode,
    inc_global_ids: Vec<Uuid>,
    exc_global_ids: Vec<Uuid>,
    global_mode: TagMatchMode,
    /// Per requested include scoped tag (each inner Vec holds all canonical IDs matching that
    /// requested name/alias across fandoms; strictly NO character-in-ship expansion).
    inc_scoped_groups: Vec<Vec<Uuid>>,
    /// Flattened include scoped IDs (used when scoped_mode == Any)
    inc_scoped_flat: Vec<Uuid>,
    exc_scoped_ids: Vec<Uuid>,
    scoped_mode: TagMatchMode,
    author_ids: Option<Vec<Uuid>>,
    include_ratings: Vec<String>,
    exclude_ratings: Vec<String>,
    include_statuses: Vec<String>,
    min_words: Option<i32>,
    max_words: Option<i32>,
    language: Option<String>,
    query: Option<String>,
    is_adult_verified: bool,
}

fn rating_db_str(r: ContentRating) -> &'static str {
    match r {
        ContentRating::General => "general",
        ContentRating::Teen => "teen",
        ContentRating::Mature => "mature",
        ContentRating::Explicit => "explicit",
    }
}

fn status_db_str(s: CompletionStatus) -> &'static str {
    match s {
        CompletionStatus::InProgress => "in_progress",
        CompletionStatus::Complete => "complete",
        CompletionStatus::Abandoned => "abandoned",
    }
}

async fn resolve_fandom_slugs(db: &PgPool, slugs: &[String]) -> AppResult<HashMap<String, Uuid>> {
    if slugs.is_empty() {
        return Ok(HashMap::new());
    }
    let lowered: Vec<String> = slugs.iter().map(|s| s.to_lowercase()).collect();
    let rows = sqlx::query(
        "SELECT id, LOWER(slug::text) AS lslug FROM fandoms WHERE LOWER(slug::text) = ANY($1)",
    )
    .bind(&lowered)
    .fetch_all(db)
    .await
    .map_err(AppError::DatabaseError)?;

    let mut map = HashMap::with_capacity(rows.len());
    for r in rows {
        let id: Uuid = r.try_get("id").map_err(AppError::DatabaseError)?;
        let slug: String = r.try_get("lslug").map_err(AppError::DatabaseError)?;
        map.insert(slug, id);
    }
    Ok(map)
}

async fn resolve_global_tag_slugs(
    db: &PgPool,
    slugs: &[String],
) -> AppResult<HashMap<String, Uuid>> {
    if slugs.is_empty() {
        return Ok(HashMap::new());
    }
    let lowered: Vec<String> = slugs.iter().map(|s| s.to_lowercase()).collect();
    let rows = sqlx::query(
        "SELECT id, LOWER(slug::text) AS lslug FROM global_tags WHERE LOWER(slug::text) = ANY($1)",
    )
    .bind(&lowered)
    .fetch_all(db)
    .await
    .map_err(AppError::DatabaseError)?;

    let mut map = HashMap::with_capacity(rows.len());
    for r in rows {
        let id: Uuid = r.try_get("id").map_err(AppError::DatabaseError)?;
        let slug: String = r.try_get("lslug").map_err(AppError::DatabaseError)?;
        map.insert(slug, id);
    }
    Ok(map)
}

/// Resolves a single scoped tag input string (canonical name OR alias, accent-insensitive)
/// to all matching `scoped_tags.id` values. Strictly matches explicit scoped tags only
/// (no implicit `relationship_characters` expansion).
async fn resolve_scoped_tag_ids(db: &PgPool, raw_input: &str) -> AppResult<Vec<Uuid>> {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let normalized = tag_service::normalize_tag_string(trimmed);
    let ids: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT DISTINCT st.id
        FROM scoped_tags st
        LEFT JOIN tag_aliases ta ON ta.scoped_tag_id = st.id
        WHERE LOWER(ff2k_unaccent(st.canonical_name::text)) = LOWER(ff2k_unaccent($1))
           OR ($2 != '' AND ta.normalized_alias = $2)
           OR LOWER(ff2k_unaccent(ta.alias_name::text)) = LOWER(ff2k_unaccent($1))
        "#,
    )
    .bind(trimmed)
    .bind(&normalized)
    .fetch_all(db)
    .await
    .map_err(AppError::DatabaseError)?;

    Ok(ids)
}

async fn resolve_filters(db: &PgPool, filter: &ListWorksFilter) -> AppResult<ResolvedFilters> {
    let mut out = ResolvedFilters {
        fandom_id: filter.fandom_id,
        fandom_mode: filter.fandom_mode,
        global_mode: filter.global_tag_mode,
        scoped_mode: filter.scoped_tag_mode,
        include_ratings: filter
            .include_ratings
            .iter()
            .map(|r| rating_db_str(*r).to_string())
            .collect(),
        exclude_ratings: filter
            .exclude_ratings
            .iter()
            .map(|r| rating_db_str(*r).to_string())
            .collect(),
        include_statuses: filter
            .include_statuses
            .iter()
            .map(|s| status_db_str(*s).to_string())
            .collect(),
        min_words: filter.min_words,
        max_words: filter.max_words,
        language: filter
            .language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        query: filter
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        is_adult_verified: filter.is_adult_verified,
        ..Default::default()
    };

    // 1. Fandoms (merge legacy fandom_slug + include_fandoms)
    let mut inc_fandom_slugs: Vec<String> = filter
        .include_fandoms
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(slug) = filter
        .fandom_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !inc_fandom_slugs
            .iter()
            .any(|s| s.eq_ignore_ascii_case(slug))
        {
            inc_fandom_slugs.push(slug.to_string());
        }
    }
    if !inc_fandom_slugs.is_empty() {
        let map = resolve_fandom_slugs(db, &inc_fandom_slugs).await?;
        for s in &inc_fandom_slugs {
            if let Some(id) = map.get(&s.to_lowercase()) {
                if !out.inc_fandom_ids.contains(id) {
                    out.inc_fandom_ids.push(*id);
                }
            } else if filter.fandom_mode == TagMatchMode::All {
                out.impossible = true;
                return Ok(out);
            }
        }
        if out.inc_fandom_ids.is_empty() {
            out.impossible = true;
            return Ok(out);
        }
    }

    let exc_fandom_slugs: Vec<String> = filter
        .exclude_fandoms
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !exc_fandom_slugs.is_empty() {
        let map = resolve_fandom_slugs(db, &exc_fandom_slugs).await?;
        out.exc_fandom_ids = map.into_values().collect();
    }

    // 2. Global tags (Warnings, Categories, Flavors/Tropes)
    let inc_global_slugs: Vec<String> = filter
        .include_global_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !inc_global_slugs.is_empty() {
        let map = resolve_global_tag_slugs(db, &inc_global_slugs).await?;
        for s in &inc_global_slugs {
            if let Some(id) = map.get(&s.to_lowercase()) {
                if !out.inc_global_ids.contains(id) {
                    out.inc_global_ids.push(*id);
                }
            } else if filter.global_tag_mode == TagMatchMode::All {
                out.impossible = true;
                return Ok(out);
            }
        }
        if out.inc_global_ids.is_empty() {
            out.impossible = true;
            return Ok(out);
        }
    }

    let exc_global_slugs: Vec<String> = filter
        .exclude_global_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !exc_global_slugs.is_empty() {
        let map = resolve_global_tag_slugs(db, &exc_global_slugs).await?;
        out.exc_global_ids = map.into_values().collect();
    }

    // 3. Scoped tags (Ships & Characters — explicit tags only, alias-resolved)
    let inc_scoped_inputs: Vec<String> = filter
        .include_scoped_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !inc_scoped_inputs.is_empty() {
        for raw in &inc_scoped_inputs {
            let ids = resolve_scoped_tag_ids(db, raw).await?;
            if ids.is_empty() {
                if filter.scoped_tag_mode == TagMatchMode::All {
                    out.impossible = true;
                    return Ok(out);
                }
            } else {
                for id in &ids {
                    if !out.inc_scoped_flat.contains(id) {
                        out.inc_scoped_flat.push(*id);
                    }
                }
                out.inc_scoped_groups.push(ids);
            }
        }
        if out.inc_scoped_flat.is_empty() {
            out.impossible = true;
            return Ok(out);
        }
    }

    let exc_scoped_inputs: Vec<String> = filter
        .exclude_scoped_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !exc_scoped_inputs.is_empty() {
        for raw in &exc_scoped_inputs {
            let ids = resolve_scoped_tag_ids(db, raw).await?;
            for id in ids {
                if !out.exc_scoped_ids.contains(&id) {
                    out.exc_scoped_ids.push(id);
                }
            }
        }
    }

    // 4. Author username filter -> user IDs via trigram/unaccent match
    if let Some(author) = filter
        .author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pattern = format!("%{}%", author);
        let user_ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM users WHERE ff2k_unaccent(username::text) ILIKE ff2k_unaccent($1)",
        )
        .bind(&pattern)
        .fetch_all(db)
        .await
        .map_err(AppError::DatabaseError)?;

        if user_ids.is_empty() {
            out.impossible = true;
            return Ok(out);
        }
        out.author_ids = Some(user_ids);
    }

    Ok(out)
}

fn append_resolved_where_clauses<'a>(
    builder: &mut QueryBuilder<'a, sqlx::Postgres>,
    rf: &'a ResolvedFilters,
) {
    builder.push(" WHERE w.status = 'published' ");

    if !rf.is_adult_verified {
        builder.push(" AND w.rating != 'explicit' ");
    }

    if let Some(fid) = rf.fandom_id {
        builder
            .push(" AND d.fandom_ids @> ARRAY[")
            .push_bind(fid)
            .push("]::uuid[] ");
    }

    if !rf.inc_fandom_ids.is_empty() {
        match rf.fandom_mode {
            TagMatchMode::Any => {
                builder
                    .push(" AND d.fandom_ids && ")
                    .push_bind(&rf.inc_fandom_ids);
            }
            TagMatchMode::All => {
                builder
                    .push(" AND d.fandom_ids @> ")
                    .push_bind(&rf.inc_fandom_ids);
            }
        }
    }
    if !rf.exc_fandom_ids.is_empty() {
        builder
            .push(" AND NOT (d.fandom_ids && ")
            .push_bind(&rf.exc_fandom_ids)
            .push(") ");
    }

    if !rf.inc_global_ids.is_empty() {
        match rf.global_mode {
            TagMatchMode::Any => {
                builder
                    .push(" AND d.global_tag_ids && ")
                    .push_bind(&rf.inc_global_ids);
            }
            TagMatchMode::All => {
                builder
                    .push(" AND d.global_tag_ids @> ")
                    .push_bind(&rf.inc_global_ids);
            }
        }
    }
    if !rf.exc_global_ids.is_empty() {
        builder
            .push(" AND NOT (d.global_tag_ids && ")
            .push_bind(&rf.exc_global_ids)
            .push(") ");
    }

    if !rf.inc_scoped_flat.is_empty() {
        match rf.scoped_mode {
            TagMatchMode::Any => {
                builder
                    .push(" AND d.scoped_tag_ids && ")
                    .push_bind(&rf.inc_scoped_flat);
            }
            TagMatchMode::All => {
                for group_ids in &rf.inc_scoped_groups {
                    if group_ids.len() == 1 {
                        builder
                            .push(" AND d.scoped_tag_ids @> ")
                            .push_bind(group_ids);
                    } else {
                        // Same canonical name exists in multiple fandoms; any matching ID satisfies this rule
                        builder
                            .push(" AND d.scoped_tag_ids && ")
                            .push_bind(group_ids);
                    }
                }
            }
        }
    }
    if !rf.exc_scoped_ids.is_empty() {
        builder
            .push(" AND NOT (d.scoped_tag_ids && ")
            .push_bind(&rf.exc_scoped_ids)
            .push(") ");
    }

    if let Some(author_ids) = &rf.author_ids {
        builder.push(" AND d.author_ids && ").push_bind(author_ids);
    }

    if !rf.include_ratings.is_empty() {
        builder
            .push(" AND w.rating::text = ANY(")
            .push_bind(&rf.include_ratings)
            .push(") ");
    }
    if !rf.exclude_ratings.is_empty() {
        builder
            .push(" AND NOT (w.rating::text = ANY(")
            .push_bind(&rf.exclude_ratings)
            .push(")) ");
    }

    if !rf.include_statuses.is_empty() {
        builder
            .push(" AND w.completion_status::text = ANY(")
            .push_bind(&rf.include_statuses)
            .push(") ");
    }

    if let Some(min_w) = rf.min_words {
        builder.push(" AND w.word_count >= ").push_bind(min_w);
    }
    if let Some(max_w) = rf.max_words {
        builder.push(" AND w.word_count <= ").push_bind(max_w);
    }

    if let Some(lang) = &rf.language {
        builder
            .push(" AND LOWER(w.language) = LOWER(")
            .push_bind(lang)
            .push(") ");
    }

    if let Some(q) = &rf.query {
        let like_pat = format!("%{}%", q);
        builder
            .push(" AND (d.search_vector @@ websearch_to_tsquery('english', ff2k_unaccent(")
            .push_bind(q)
            .push(")) OR d.search_text ILIKE ff2k_unaccent(")
            .push_bind(like_pat)
            .push(")) ");
    }
}

impl SearchBackend for PostgresSearchBackend {
    fn search_works<'a>(
        &'a self,
        filter: &'a ListWorksFilter,
    ) -> Pin<Box<dyn Future<Output = AppResult<SearchWorksResult>> + Send + 'a>> {
        Box::pin(async move {
            let rf = resolve_filters(&self.db, filter).await?;
            if rf.impossible {
                return Ok(SearchWorksResult {
                    works: Vec::new(),
                    total: 0,
                });
            }

            let limit = filter.limit.clamp(1, 100);
            let offset = filter.offset.max(0);

            // 1. Total count
            let mut count_qb = QueryBuilder::<sqlx::Postgres>::new(
                "SELECT COUNT(*) FROM works w JOIN work_search_documents d ON d.work_id = w.id",
            );
            append_resolved_where_clauses(&mut count_qb, &rf);
            let total: i64 = count_qb
                .build_query_scalar()
                .fetch_one(&self.db)
                .await
                .map_err(AppError::DatabaseError)?;

            if total == 0 || offset >= total {
                return Ok(SearchWorksResult {
                    works: Vec::new(),
                    total,
                });
            }

            // 2. Ranked & paginated rows
            let mut list_qb = QueryBuilder::<sqlx::Postgres>::new(
                r#"
                SELECT w.id, w.title, w.slug, w.summary, w.authors_note, w.rating,
                       w.language, w.word_count, w.chapter_count, w.likes_count, w.views_count,
                       w.bayesian_score, w.status, w.completion_status, w.is_locked,
                       w.cover_image_url, w.minhash_signature, w.created_at, w.updated_at
                FROM works w
                JOIN work_search_documents d ON d.work_id = w.id
                "#,
            );
            append_resolved_where_clauses(&mut list_qb, &rf);

            let sort = filter.sort.unwrap_or_default();
            match sort {
                WorkSortOrder::Relevance => {
                    if let Some(q) = &rf.query {
                        list_qb
                            .push(" ORDER BY (ts_rank_cd(d.search_vector, websearch_to_tsquery('english', ff2k_unaccent(")
                            .push_bind(q)
                            .push(")), 32) + similarity(ff2k_unaccent(w.title::text), ff2k_unaccent(")
                            .push_bind(q)
                            .push("))) DESC, w.bayesian_score DESC, w.updated_at DESC ");
                    } else {
                        list_qb.push(" ORDER BY w.updated_at DESC ");
                    }
                }
                WorkSortOrder::DateUpdated => {
                    list_qb.push(" ORDER BY w.updated_at DESC ");
                }
                WorkSortOrder::HighestRated => {
                    list_qb.push(" ORDER BY w.bayesian_score DESC, w.updated_at DESC ");
                }
                WorkSortOrder::MostPopular => {
                    list_qb.push(" ORDER BY w.likes_count DESC, w.updated_at DESC ");
                }
                WorkSortOrder::MostRead => {
                    list_qb.push(" ORDER BY w.views_count DESC, w.updated_at DESC ");
                }
            }

            list_qb
                .push(" LIMIT ")
                .push_bind(limit)
                .push(" OFFSET ")
                .push_bind(offset);

            let works: Vec<Work> = list_qb
                .build_query_as::<Work>()
                .fetch_all(&self.db)
                .await
                .map_err(AppError::DatabaseError)?;

            Ok(SearchWorksResult { works, total })
        })
    }

    fn count_works<'a>(
        &'a self,
        filter: &'a ListWorksFilter,
    ) -> Pin<Box<dyn Future<Output = AppResult<i64>> + Send + 'a>> {
        Box::pin(async move {
            let rf = resolve_filters(&self.db, filter).await?;
            if rf.impossible {
                return Ok(0);
            }

            let mut count_qb = QueryBuilder::<sqlx::Postgres>::new(
                "SELECT COUNT(*) FROM works w JOIN work_search_documents d ON d.work_id = w.id",
            );
            append_resolved_where_clauses(&mut count_qb, &rf);
            let total: i64 = count_qb
                .build_query_scalar()
                .fetch_one(&self.db)
                .await
                .map_err(AppError::DatabaseError)?;

            Ok(total)
        })
    }

    fn refresh_work<'a>(
        &'a self,
        work_id: Uuid,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + 'a>> {
        Box::pin(async move {
            sqlx::query("SELECT ff2k_refresh_work_search_document($1)")
                .bind(work_id)
                .execute(&self.db)
                .await
                .map_err(AppError::DatabaseError)?;
            Ok(())
        })
    }
}

/// Convenience facade using the active `SearchBackend` (Phase 1: PostgreSQL).
pub fn default_backend(state: &AppState) -> PostgresSearchBackend {
    PostgresSearchBackend::new(state.db().clone())
}

pub async fn search_works(
    state: &AppState,
    filter: &ListWorksFilter,
) -> AppResult<SearchWorksResult> {
    default_backend(state).search_works(filter).await
}

pub async fn count_works(state: &AppState, filter: &ListWorksFilter) -> AppResult<i64> {
    default_backend(state).count_works(filter).await
}

pub async fn refresh_work_search_document(state: &AppState, work_id: Uuid) -> AppResult<()> {
    default_backend(state).refresh_work(work_id).await
}
