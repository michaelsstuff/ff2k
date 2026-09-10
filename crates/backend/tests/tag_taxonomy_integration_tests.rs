use backend::{services::tag_service, state::AppState};
use deadpool_redis::{Config as RedisConfig, Runtime};
use shared::{config::AppConfig, models::ScopedTagType, BlobStorageClient};
use sqlx::postgres::PgPoolOptions;
use std::time::Duration;
use uuid::Uuid;

async fn get_test_pool(config: &AppConfig) -> Option<sqlx::PgPool> {
    let db = match PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(2))
        .connect(&config.database_url)
        .await
    {
        Ok(pool) => pool,
        Err(e) => {
            eprintln!("Skipping integration test; DB not available: {:?}", e);
            return None;
        }
    };

    if let Err(e) = sqlx::migrate!("../../migrations").run(&db).await {
        eprintln!("Migration error: {:?}", e);
    }
    Some(db)
}

#[tokio::test]
async fn test_tag_taxonomy_joins_and_alias_resolution() {
    let config = match AppConfig::load_from_env() {
        Ok(c) => c,
        Err(_) => return,
    };
    let pool = match get_test_pool(&config).await {
        Some(p) => p,
        None => return,
    };
    let redis_cfg = RedisConfig::from_url(&config.redis_url);
    let redis = match redis_cfg.create_pool(Some(Runtime::Tokio1)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Skipping tag taxonomy test; Redis not available: {:?}", e);
            return;
        }
    };
    let storage = BlobStorageClient::new(&config).await;
    let state = AppState::new(pool.clone(), redis, config, storage);

    // 1. Seed Global Tags (Category & Warning) with unique names/slugs
    let suffix = Uuid::new_v4().simple().to_string();
    let cat_id = Uuid::new_v4();
    let warn_id = Uuid::new_v4();
    let cat_name = format!("Sci-Fi {}", &suffix[..6]);
    let cat_slug = format!("sci-fi-{}", &suffix[..6]);
    let warn_name = format!("Custom Warning {}", &suffix[..6]);
    let warn_slug = format!("custom-warning-{}", &suffix[..6]);
    sqlx::query(
        r#"
        INSERT INTO global_tags (id, tag_type, name, slug, description)
        VALUES ($1, 'category'::global_tag_type, $2, $3, 'Sci-Fi works'),
               ($4, 'warning'::global_tag_type, $5, $6, 'Canonical warning')
        "#,
    )
    .bind(cat_id)
    .bind(&cat_name)
    .bind(&cat_slug)
    .bind(warn_id)
    .bind(&warn_name)
    .bind(&warn_slug)
    .execute(&pool)
    .await
    .expect("Failed to insert global tags");

    // 2. Seed Fandom
    let fandom_id = Uuid::new_v4();
    let fandom_name = format!("Doctor Who {}", &suffix[..6]);
    let fandom_slug = format!("doctor-who-{}", &suffix[..6]);
    sqlx::query(
        "INSERT INTO fandoms (id, name, slug, description) VALUES ($1, $2, $3, 'Time travel sci-fi series')"
    )
    .bind(fandom_id)
    .bind(&fandom_name)
    .bind(&fandom_slug)
    .execute(&pool)
    .await
    .expect("Failed to insert fandom");

    // 3. Seed Canonical Scoped Tag (Character: "The Doctor")
    let doc_id = Uuid::new_v4();
    let doc_name = format!("The Doctor {}", &suffix[..6]);
    let doc_slug = format!("the-doctor-{}", &suffix[..6]);
    sqlx::query(
        r#"
        INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical)
        VALUES ($1, $2, 'character'::scoped_tag_type, $3, $4, TRUE)
        "#,
    )
    .bind(doc_id)
    .bind(fandom_id)
    .bind(&doc_name)
    .bind(&doc_slug)
    .execute(&pool)
    .await
    .expect("Failed to insert canonical character tag");

    // 4. Seed Tag Alias ("Ten" pointing to canonical "The Doctor")
    let alias_raw = format!("Ten {}", &suffix[..6]);
    let normalized = tag_service::normalize_tag_string(&alias_raw);
    sqlx::query(
        r#"
        INSERT INTO tag_aliases (scoped_tag_id, alias_name, normalized_alias)
        VALUES ($1, $2, $3)
        "#,
    )
    .bind(doc_id)
    .bind(&alias_raw)
    .bind(&normalized)
    .execute(&pool)
    .await
    .expect("Failed to insert tag alias");

    // 5. Test Taxonomy Listing Queries via tag_service
    let global_tags = tag_service::list_all_global_tags(&state)
        .await
        .expect("list_all_global_tags failed");
    assert!(global_tags
        .iter()
        .any(|t| t.id == cat_id && t.name == cat_name));
    assert!(global_tags
        .iter()
        .any(|t| t.id == warn_id && t.name == warn_name));

    let fandoms = tag_service::list_all_fandoms(&state)
        .await
        .expect("list_all_fandoms failed");
    assert!(fandoms
        .iter()
        .any(|f| f.id == fandom_id && f.name == fandom_name));

    let fetched_fandom = tag_service::get_fandom_by_slug(&state, &fandom_slug)
        .await
        .expect("get_fandom_by_slug failed");
    assert_eq!(fetched_fandom.id, fandom_id);

    let scoped_tags = tag_service::list_fandom_scoped_tags(&state, fandom_id)
        .await
        .expect("list_fandom_scoped_tags failed");
    assert!(scoped_tags
        .iter()
        .any(|st| st.id == doc_id && st.canonical_name == doc_name));

    // 6. Test Multi-Table Join & Alias Resolution:
    // Resolve "Ten <suffix> / Rose Tyler <suffix>" - should resolve "Ten <suffix>" to "The Doctor <suffix>" (doc_id) via alias join,
    // and provision "Rose Tyler <suffix>" as a new canonical character, then link them in relationship_characters M:N.
    let rose_name = format!("Rose Tyler {}", &suffix[..6]);
    let rel_input = vec![format!("{} / {}", alias_raw, rose_name)];
    let resolved_rel_ids = tag_service::resolve_or_create_scoped_tags(
        &state,
        fandom_id,
        ScopedTagType::Relation,
        &rel_input,
    )
    .await
    .expect("resolve_or_create_scoped_tags failed");

    assert_eq!(resolved_rel_ids.len(), 1);
    let rel_tag_id = resolved_rel_ids[0];

    // Verify relationship characters join query:
    // Multi-table join between relationship_characters and scoped_tags
    let constituent_characters: Vec<(String, i32)> = sqlx::query_as(
        r#"
        SELECT st.canonical_name, rc.position
        FROM relationship_characters rc
        JOIN scoped_tags st ON rc.character_id = st.id
        WHERE rc.relationship_id = $1
        ORDER BY rc.position ASC
        "#,
    )
    .bind(rel_tag_id)
    .fetch_all(&pool)
    .await
    .expect("Query relationship characters failed");

    assert_eq!(constituent_characters.len(), 2);
    assert_eq!(constituent_characters[0].0, doc_name); // Alias "Ten" resolved to canonical "The Doctor"
    assert_eq!(constituent_characters[0].1, 0);
    assert_eq!(constituent_characters[1].0, rose_name); // Provisioned canonical
    assert_eq!(constituent_characters[1].1, 1);
}
