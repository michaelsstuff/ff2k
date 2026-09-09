use crate::state::AppState;
use shared::{
    models::{Fandom, GlobalTag, ScopedTag, ScopedTagType},
    AppError, AppResult,
};

use uuid::Uuid;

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

        sqlx::query(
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

        // Seed alias table with normalized form scoped to this tag
        let _ = sqlx::query(
            r#"
            INSERT INTO tag_aliases (scoped_tag_id, alias_name, normalized_alias)
            VALUES ($1, $2, $3)
            ON CONFLICT (scoped_tag_id, normalized_alias) DO NOTHING
            "#,
        )
        .bind(new_tag_id)
        .bind(trimmed)
        .bind(&normalized)
        .execute(&mut *tx)
        .await;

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
                        let _ = sqlx::query(
                            r#"
                            INSERT INTO relationship_characters (relationship_id, character_id, position)
                            VALUES ($1, $2, $3)
                            ON CONFLICT (relationship_id, character_id) DO UPDATE SET position = EXCLUDED.position
                            "#
                        )
                        .bind(new_tag_id)
                        .bind(char_id)
                        .bind(pos as i32)
                        .execute(state.db())
                        .await;
                    }
                }
            }
        }

        resolved_ids.push(new_tag_id);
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
