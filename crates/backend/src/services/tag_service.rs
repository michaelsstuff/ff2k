use crate::state::AppState;
use serde::Serialize;
use shared::{
    models::{Fandom, GlobalTag, ScopedTag, ScopedTagType},
    AppError, AppResult,
};
use sqlx::Row;

use uuid::Uuid;

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct TagSearchItem {
    /// One of: "fandom", "relation", "character", "warning", "category", "flavor"
    pub kind: String,
    /// Query value used in `/works` filters (slug for fandom/global tags, canonical_name for scoped tags)
    pub value: String,
    /// Human-readable display label
    pub label: String,
    /// Parent fandom name for scoped tags (characters / relationships)
    pub fandom_name: Option<String>,
    /// Matched synonym/alias when resolved via `tag_aliases`
    pub matched_alias: Option<String>,
}

/// Normalizes tag input for case-insensitive and punctuation-insensitive matching.
pub fn normalize_tag_string(input: &str) -> String {
    input
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '/' || *c == ' ')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<&str>>()
        .join(" ")
}

/// Resolves a list of scoped tag input strings (characters or relationships)
/// to their canonical ScopedTag IDs under the given fandom.
/// If an input matches a known alias, it resolves to the alias's canonical tag.
/// If not found, it dynamically provisions the scoped tag under the fandom.
pub async fn resolve_or_create_scoped_tags(
    state: &AppState,
    fandom_id: Uuid,
    tag_type: ScopedTagType,
    tag_names: &[String],
) -> AppResult<Vec<Uuid>> {
    let mut resolved_ids = Vec::with_capacity(tag_names.len());

    for raw_name in tag_names {
        let trimmed = raw_name.trim();
        if trimmed.is_empty() {
            continue;
        }

        let normalized = normalize_tag_string(trimmed);

        // 1. Check if normalized alias exists for THIS fandom in tag_aliases
        let alias_match: Option<Uuid> = sqlx::query_scalar(
            r#"
            SELECT ta.scoped_tag_id
            FROM tag_aliases ta
            JOIN scoped_tags st ON ta.scoped_tag_id = st.id
            WHERE st.fandom_id = $1 AND ta.normalized_alias = $2
            "#,
        )
        .bind(fandom_id)
        .bind(&normalized)
        .fetch_optional(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

        if let Some(tag_id) = alias_match {
            resolved_ids.push(tag_id);
            continue;
        }

        // 2. Check if canonical tag exists in scoped_tags for this fandom
        let tag_type_str = match tag_type {
            ScopedTagType::Character => "character",
            ScopedTagType::Relation => "relation",
        };

        let existing_tag: Option<Uuid> = sqlx::query_scalar(
            r#"
            SELECT id
            FROM scoped_tags
            WHERE fandom_id = $1 AND tag_type = $2::scoped_tag_type AND LOWER(canonical_name) = LOWER($3)
            "#
        )
        .bind(fandom_id)
        .bind(tag_type_str)
        .bind(trimmed)
        .fetch_optional(state.db())
        .await
        .map_err(AppError::DatabaseError)?;

        if let Some(tag_id) = existing_tag {
            resolved_ids.push(tag_id);
            continue;
        }

        // 3. Create new canonical scoped tag and seed alias
        let new_tag_id = Uuid::new_v4();
        let slug = normalized.replace(' ', "-").replace('/', "-x-");

        let mut tx = state.db().begin().await.map_err(AppError::DatabaseError)?;

        let tag_id: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical)
            VALUES ($1, $2, $3::scoped_tag_type, $4, $5, TRUE)
            ON CONFLICT (fandom_id, tag_type, canonical_name) DO UPDATE SET canonical_name = EXCLUDED.canonical_name
            RETURNING id
            "#
        )
        .bind(new_tag_id)
        .bind(fandom_id)
        .bind(tag_type_str)
        .bind(trimmed)
        .bind(&slug)
        .fetch_one(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

        // Seed alias table with normalized form scoped to the canonical tag id returned by Postgres
        sqlx::query(
            r#"
            INSERT INTO tag_aliases (scoped_tag_id, alias_name, normalized_alias)
            VALUES ($1, $2, $3)
            ON CONFLICT (scoped_tag_id, normalized_alias) DO NOTHING
            "#,
        )
        .bind(tag_id)
        .bind(trimmed)
        .bind(&normalized)
        .execute(&mut *tx)
        .await
        .map_err(AppError::DatabaseError)?;

        tx.commit().await.map_err(AppError::DatabaseError)?;

        // If this is a romantic relationship tag (/), decompose and link constituent characters in relationship_characters (M:N)
        if tag_type == ScopedTagType::Relation {
            let char_parts: Vec<String> = trimmed
                .split('/')
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect();

            if char_parts.len() >= 2 {
                // Box::pin recursive call to resolve constituent characters
                if let Ok(char_ids) = Box::pin(resolve_or_create_scoped_tags(
                    state,
                    fandom_id,
                    ScopedTagType::Character,
                    &char_parts,
                ))
                .await
                {
                    for (pos, char_id) in char_ids.into_iter().enumerate() {
                        if let Err(e) = sqlx::query(
                            r#"
                            INSERT INTO relationship_characters (relationship_id, character_id, position)
                            VALUES ($1, $2, $3)
                            ON CONFLICT (relationship_id, character_id) DO UPDATE SET position = EXCLUDED.position
                            "#
                        )
                        .bind(tag_id)
                        .bind(char_id)
                        .bind(pos as i32)
                        .execute(state.db())
                        .await
                        {
                            tracing::warn!(
                                relationship_id = %tag_id,
                                character_id = %char_id,
                                "Failed to link relationship_characters: {:?}",
                                e
                            );
                        }
                    }
                }
            }
        }

        resolved_ids.push(tag_id);
    }

    Ok(resolved_ids)
}

pub async fn list_all_global_tags(state: &AppState) -> AppResult<Vec<GlobalTag>> {
    sqlx::query_as::<_, GlobalTag>(
        "SELECT id, tag_type, name, slug, description, created_at FROM global_tags ORDER BY tag_type, name ASC"
    )
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)
}

pub async fn list_all_fandoms(state: &AppState) -> AppResult<Vec<Fandom>> {
    sqlx::query_as::<_, Fandom>(
        "SELECT id, name, slug, parent_fandom_id, description, created_at FROM fandoms ORDER BY name ASC"
    )
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)
}

pub async fn get_fandom_by_slug(state: &AppState, slug: &str) -> AppResult<Fandom> {
    sqlx::query_as::<_, Fandom>(
        "SELECT id, name, slug, parent_fandom_id, description, created_at FROM fandoms WHERE slug = $1"
    )
    .bind(slug)
    .fetch_optional(state.db())
    .await
    .map_err(AppError::DatabaseError)?
    .ok_or_else(|| AppError::NotFound(format!("Fandom '{}' not found", slug)))
}

pub async fn list_fandom_scoped_tags(
    state: &AppState,
    fandom_id: Uuid,
) -> AppResult<Vec<ScopedTag>> {
    sqlx::query_as::<_, ScopedTag>(
        r#"
        SELECT id, fandom_id, tag_type, canonical_name, slug,
               is_canonical, canonical_tag_id, created_at
        FROM scoped_tags
        WHERE fandom_id = $1 AND is_canonical = TRUE
        ORDER BY canonical_name ASC
        "#,
    )
    .bind(fandom_id)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)
}

pub async fn list_fandom_canonical_characters(
    state: &AppState,
    fandom_id: Uuid,
    limit: i64,
) -> AppResult<Vec<String>> {
    sqlx::query_scalar(
        "SELECT canonical_name FROM scoped_tags WHERE fandom_id = $1 AND tag_type = 'character' AND is_canonical = TRUE ORDER BY canonical_name ASC LIMIT $2"
    )
    .bind(fandom_id)
    .bind(limit)
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)
}

/// Searches across fandoms, global tags, and scoped tags (including canonical alias resolution)
/// using `pg_trgm` trigram similarity and `ff2k_unaccent` for accent- and typo-tolerant matching.
/// `kind_filter` can be: None / "all", "fandom", "scoped" (relation + character),
/// "relation", "character", "global" (warning + category + flavor), "warning", "category", "flavor".
pub async fn search_tags(
    state: &AppState,
    query: &str,
    kind_filter: Option<&str>,
    fandom_slugs: &[String],
    limit: i64,
) -> AppResult<Vec<TagSearchItem>> {
    let limit = limit.clamp(1, 50);
    let trimmed = query.trim();
    let normalized = normalize_tag_string(trimmed);
    let like_pattern = format!("%{}%", trimmed);
    let prefix_pattern = format!("{}%", trimmed);
    let alias_pattern = format!("%{}%", normalized);
    let use_trgm = trimmed.chars().count() >= 3;
    let kind = kind_filter.unwrap_or("all").trim().to_lowercase();

    let mut results: Vec<TagSearchItem> = Vec::new();

    // 1. Fandoms
    if kind == "all" || kind == "fandom" {
        let rows = if trimmed.is_empty() {
            sqlx::query("SELECT name, slug FROM fandoms ORDER BY name ASC LIMIT $1")
                .bind(limit)
                .fetch_all(state.db())
                .await
                .map_err(AppError::DatabaseError)?
        } else {
            let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(
                "SELECT name, slug FROM fandoms WHERE (ff2k_unaccent(name::text) ILIKE ff2k_unaccent(",
            );
            qb.push_bind(&like_pattern)
                .push(") OR slug ILIKE ")
                .push_bind(&like_pattern);
            if use_trgm {
                qb.push(" OR similarity(ff2k_unaccent(name::text), ff2k_unaccent(")
                    .push_bind(trimmed)
                    .push(")) >= 0.28");
            }
            qb.push(") ORDER BY CASE WHEN ff2k_unaccent(name::text) ILIKE ff2k_unaccent(")
                .push_bind(&prefix_pattern)
                .push(") THEN 0 ELSE 1 END, similarity(ff2k_unaccent(name::text), ff2k_unaccent(")
                .push_bind(trimmed)
                .push(")) DESC, name ASC LIMIT ")
                .push_bind(limit);

            qb.build()
                .fetch_all(state.db())
                .await
                .map_err(AppError::DatabaseError)?
        };

        for r in rows {
            let name: String = r.try_get("name").unwrap_or_default();
            let slug: String = r.try_get("slug").unwrap_or_default();
            results.push(TagSearchItem {
                kind: "fandom".to_string(),
                value: slug,
                label: name,
                fandom_name: None,
                matched_alias: None,
            });
        }
    }

    // 2. Scoped tags (relationships & characters) with accent/typo-tolerant alias lookup
    if matches!(kind.as_str(), "all" | "scoped" | "relation" | "character") {
        let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(
            r#"
            SELECT
                st.tag_type::text AS tag_type_str,
                st.canonical_name,
                f.name AS fandom_name,
                MIN(CASE
                    WHEN LOWER(ff2k_unaccent(st.canonical_name::text)) NOT LIKE LOWER(ff2k_unaccent(
            "#,
        );
        qb.push_bind(&like_pattern);
        qb.push(
            r#")) AND (ta.alias_name IS NOT NULL AND (
                        ff2k_unaccent(ta.alias_name::text) ILIKE ff2k_unaccent(
            "#,
        );
        qb.push_bind(&like_pattern);
        qb.push(") OR ta.normalized_alias LIKE ")
            .push_bind(&alias_pattern);
        if use_trgm {
            qb.push(" OR similarity(ff2k_unaccent(ta.alias_name::text), ff2k_unaccent(")
                .push_bind(trimmed)
                .push(")) >= 0.30");
        }
        qb.push(
            r#")) THEN ta.alias_name
                    ELSE NULL
                END) AS matched_alias
            FROM scoped_tags st
            JOIN fandoms f ON f.id = st.fandom_id
            LEFT JOIN tag_aliases ta ON ta.scoped_tag_id = st.id
            WHERE st.is_canonical = TRUE
            "#,
        );

        if kind == "relation" {
            qb.push(" AND st.tag_type = 'relation'::scoped_tag_type ");
        } else if kind == "character" {
            qb.push(" AND st.tag_type = 'character'::scoped_tag_type ");
        }

        if !fandom_slugs.is_empty() {
            qb.push(" AND f.slug = ANY(")
                .push_bind(fandom_slugs)
                .push(") ");
        }

        if !trimmed.is_empty() {
            qb.push(" AND (ff2k_unaccent(st.canonical_name::text) ILIKE ff2k_unaccent(")
                .push_bind(&like_pattern)
                .push(") OR ff2k_unaccent(ta.alias_name::text) ILIKE ff2k_unaccent(")
                .push_bind(&like_pattern)
                .push(")");
            if !normalized.is_empty() {
                qb.push(" OR ta.normalized_alias LIKE ")
                    .push_bind(&alias_pattern);
            }
            if use_trgm {
                qb.push(" OR similarity(ff2k_unaccent(st.canonical_name::text), ff2k_unaccent(")
                    .push_bind(trimmed)
                    .push(")) >= 0.28 OR similarity(ff2k_unaccent(ta.alias_name::text), ff2k_unaccent(")
                    .push_bind(trimmed)
                    .push(")) >= 0.30");
            }
            qb.push(") ");
        }

        qb.push(" GROUP BY st.id, st.tag_type, st.canonical_name, f.name ");
        if trimmed.is_empty() {
            qb.push(
                " ORDER BY CASE WHEN st.tag_type = 'relation' THEN 0 ELSE 1 END, st.canonical_name ASC ",
            );
        } else {
            qb.push(" ORDER BY CASE WHEN ff2k_unaccent(st.canonical_name::text) ILIKE ff2k_unaccent(")
                .push_bind(&prefix_pattern)
                .push(") THEN 0 WHEN ff2k_unaccent(st.canonical_name::text) ILIKE ff2k_unaccent(")
                .push_bind(&like_pattern)
                .push(") THEN 1 ELSE 2 END, GREATEST(similarity(ff2k_unaccent(st.canonical_name::text), ff2k_unaccent(")
                .push_bind(trimmed)
                .push(")), COALESCE(MAX(similarity(ff2k_unaccent(ta.alias_name::text), ff2k_unaccent(")
                .push_bind(trimmed)
                .push("))), 0)) DESC, CASE WHEN st.tag_type = 'relation' THEN 0 ELSE 1 END, st.canonical_name ASC ");
        }
        qb.push(" LIMIT ").push_bind(limit);

        let rows = qb
            .build()
            .fetch_all(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

        for r in rows {
            let tag_type_str: String = r.try_get("tag_type_str").unwrap_or_default();
            let canonical_name: String = r.try_get("canonical_name").unwrap_or_default();
            let fandom_name: Option<String> = r.try_get("fandom_name").ok();
            let matched_alias: Option<String> = if trimmed.is_empty() {
                None
            } else {
                r.try_get("matched_alias").ok().flatten()
            };
            results.push(TagSearchItem {
                kind: tag_type_str,
                value: canonical_name.clone(),
                label: canonical_name,
                fandom_name,
                matched_alias,
            });
        }
    }

    // 3. Global tags (warnings, categories, flavors)
    if matches!(
        kind.as_str(),
        "all" | "global" | "warning" | "category" | "flavor"
    ) {
        let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(
            "SELECT tag_type::text AS tag_type_str, name, slug FROM global_tags WHERE 1=1 ",
        );

        if matches!(kind.as_str(), "warning" | "category" | "flavor") {
            qb.push(" AND tag_type::text = ").push_bind(&kind);
        }

        if !trimmed.is_empty() {
            qb.push(" AND (ff2k_unaccent(name::text) ILIKE ff2k_unaccent(")
                .push_bind(&like_pattern)
                .push(") OR slug ILIKE ")
                .push_bind(&like_pattern);
            if use_trgm {
                qb.push(" OR similarity(ff2k_unaccent(name::text), ff2k_unaccent(")
                    .push_bind(trimmed)
                    .push(")) >= 0.28");
            }
            qb.push(") ");
        }

        if trimmed.is_empty() {
            qb.push(" ORDER BY tag_type ASC, name ASC LIMIT ");
        } else {
            qb.push(" ORDER BY CASE WHEN ff2k_unaccent(name::text) ILIKE ff2k_unaccent(")
                .push_bind(&prefix_pattern)
                .push(") THEN 0 ELSE 1 END, similarity(ff2k_unaccent(name::text), ff2k_unaccent(")
                .push_bind(trimmed)
                .push(")) DESC, tag_type ASC, name ASC LIMIT ");
        }
        qb.push_bind(limit);

        let rows = qb
            .build()
            .fetch_all(state.db())
            .await
            .map_err(AppError::DatabaseError)?;

        for r in rows {
            let tag_type_str: String = r.try_get("tag_type_str").unwrap_or_default();
            let name: String = r.try_get("name").unwrap_or_default();
            let slug: String = r.try_get("slug").unwrap_or_default();
            results.push(TagSearchItem {
                kind: tag_type_str,
                value: slug,
                label: name,
                fandom_name: None,
                matched_alias: None,
            });
        }
    }

    results.truncate(limit as usize);
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_tag_string() {
        assert_eq!(normalize_tag_string("  Ani / Padme  "), "ani / padme");
        assert_eq!(normalize_tag_string("Spock / Kirk!"), "spock / kirk");
    }

    #[test]
    fn test_romantic_relationship_decomposition() {
        let romantic = "Anakin Skywalker / Padmé Amidala";
        let parts: Vec<&str> = romantic.split('/').map(|s| s.trim()).collect();
        assert_eq!(parts, vec!["Anakin Skywalker", "Padmé Amidala"]);
    }
}
