use shared::{
    config::AppConfig,
    db::DatabaseContext,
    models::{CompletionStatus, ContentRating, UserRole},
    BlobStorageClient,
};
use sqlx::PgPool;
use uuid::Uuid;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenvy::dotenv().ok();

    let if_empty = std::env::args().any(|arg| arg == "--if-empty")
        || std::env::var("SEED_IF_EMPTY")
            .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
            .unwrap_or(false);

    println!("🌱 Starting FF2K Comprehensive Seeder...");

    let config = AppConfig::load_from_env()?;
    let ctx = DatabaseContext::new(&config).await?;
    let pool = ctx.db.clone();
    let storage = BlobStorageClient::new(&config).await;

    println!("⚡ Running database migrations...");
    ctx.run_migrations().await?;

    if if_empty {
        let has_works: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM works)")
            .fetch_one(&pool)
            .await?;
        if has_works {
            println!("⏭️  Database already contains works; skipping --if-empty seed.");
            return Ok(());
        }
        println!("📦 Database has no works yet; seeding initial test dataset...");
        // Reset migration-seeded scoped tags so deterministic seeder UUIDs do not collide
        // with unique_fandom_scoped_tag, while preserving any existing users.
        sqlx::query("DELETE FROM relationship_characters")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM tag_aliases")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM scoped_tags")
            .execute(&pool)
            .await?;
    } else {
        // 1. Clean previous data (full reset mode for local development / E2E tests)
        println!("🧹 Cleaning old test data...");
        sqlx::query("DELETE FROM user_recommendation_dismissals")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM work_co_reading_edges")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM work_vibe_receipts")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM work_vibe_tallies")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM work_taste_profiles")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM user_work_progress")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM user_chapter_progress")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM work_likes").execute(&pool).await?;
        sqlx::query("DELETE FROM series_works")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM series_authors")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM series").execute(&pool).await?;
        sqlx::query("DELETE FROM chapters").execute(&pool).await?;
        sqlx::query("DELETE FROM work_authors")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM work_fandoms")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM work_global_tags")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM work_scoped_tags")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM relationship_characters")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM tag_aliases")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM scoped_tags")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM works").execute(&pool).await?;
        sqlx::query("DELETE FROM moderation_audit_logs")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM user_reports")
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM author_moderation_notices")
            .execute(&pool)
            .await?;
        sqlx::query(
            "DELETE FROM user_identities WHERE user_id != \x2700000000-0000-0000-0000-000000000000\x27",
        )
        .execute(&pool)
        .await?;
        sqlx::query("DELETE FROM users WHERE id != \x2700000000-0000-0000-0000-000000000000\x27")
            .execute(&pool)
            .await?;
    }

    let default_pwd_hash = shared::crypto::hash_password("Password123!")
        .map_err(|e| anyhow::anyhow!("Failed to hash seed password: {}", e))?;

    // 2. Insert Users
    println!("👥 Seeding Users & Authors (All passwords: Password123!)...");
    let users = vec![
        // Quick QA Testing Accounts
        ("10000000-0000-0000-0000-000000000001", "admin1", "admin1@example.com", UserRole::Admin, "1990-01-01", true, true, "US", "Primary system administrator test account with full governance and telemetry access.", true),
        ("10000000-0000-0000-0000-000000000002", "mod1", "mod1@example.com", UserRole::Moderator, "1992-03-15", true, true, "US", "Staff content moderator test account with reports queue and moderation tools access.", true),
        ("10000000-0000-0000-0000-000000000003", "author1", "author1@example.com", UserRole::Author, "1995-07-20", true, true, "US", "Primary author test account with multi-chapter published works and studio management.", true),
        ("10000000-0000-0000-0000-000000000004", "reader1", "reader1@example.com", UserRole::Reader, "1998-11-10", true, true, "US", "Adult verified reader (18+) test account with active reading shelf and favorites.", true),
        ("10000000-0000-0000-0000-000000000005", "reader2", "reader2@example.com", UserRole::Reader, "2011-06-15", false, false, "US", "Teen reader test account (Under 18 / General Content Only) for age gate verification testing.", true),

        // Community Staff
        ("20000000-0000-0000-0000-000000000001", "cyber_warden", "warden@ff2k.local", UserRole::Admin, "1988-04-12", true, true, "DE", "Site infrastructure architect and platform reliability engineer.", true),
        ("20000000-0000-0000-0000-000000000002", "starlight_mod", "starlight@ff2k.local", UserRole::Moderator, "1994-09-28", true, true, "GB", "Community safety guardian, tag taxonomist, and archive steward.", true),
        ("20000000-0000-0000-0000-000000000003", "astral_watcher", "astral@ff2k.local", UserRole::Moderator, "1991-12-05", true, true, "CA", "Triage team lead handling plagiarism reports and content rating classifications.", true),

        // Community Authors
        ("30000000-0000-0000-0000-000000000001", "cosmic_scribe", "scribe@archive.io", UserRole::Author, "1993-05-25", true, true, "US", "Sci-fi worldbuilder and space opera enthusiast. Exploring the far reaches of the galaxy.", true),
        ("30000000-0000-0000-0000-000000000002", "velvet_chronicles", "velvet@fanfic.club", UserRole::Author, "1989-08-13", true, true, "FR", "Writer of political intrigue, high society dramas, and slow burn romance fics.", true),
        ("30000000-0000-0000-0000-000000000003", "shadow_weaver", "shadow_weaver@darkspace.net", UserRole::Author, "1991-04-19", true, true, "US", "Action sequences, dark fantasy themes, and deep character psychology.", false),
        ("30000000-0000-0000-0000-000000000004", "pixel_quill", "quill@hogwarts.net", UserRole::Author, "1996-09-19", true, true, "GB", "Hogwarts historian, lore theory crafter, and mystery author.", true),
        ("30000000-0000-0000-0000-000000000005", "quantum_spark", "quantum@starklab.org", UserRole::Author, "1985-05-29", true, true, "US", "Tech geek, multiverse theorist, and speculative fiction writer.", true),
        ("30000000-0000-0000-0000-000000000006", "midnight_ink", "midnight@middleearth.dev", UserRole::Author, "1990-10-14", true, true, "NZ", "Epic fantasy novelist celebrating friendship, hope, and high adventures in Middle-earth.", true),

        // Community Readers (6 Adult 18+, 4 Under 18)
        ("40000000-0000-0000-0000-000000000001", "nebula_drifter", "nebula@reading.org", UserRole::Reader, "1995-02-14", true, true, "US", "Avid reader of space adventures, alternate universes, and epic slow burns.", true),
        ("40000000-0000-0000-0000-000000000002", "caffeine_and_fics", "caffeine@books.me", UserRole::Reader, "1997-06-22", true, true, "CA", "Late night reader sustained purely by strong coffee and 100k+ word slow burns.", true),
        ("40000000-0000-0000-0000-000000000003", "paper_lanterns", "lanterns@shelf.co", UserRole::Reader, "1999-03-30", true, true, "JP", "Collecting the coziest found-family and slice-of-life fanfiction across all fandoms.", true),
        ("40000000-0000-0000-0000-000000000004", "crypto_reader", "crypto_reader@web3.io", UserRole::Reader, "1992-11-08", true, true, "CH", "Privacy advocate exploring high-performance SSR archives and decentralized storage.", false),
        ("40000000-0000-0000-0000-000000000005", "velvet_skies", "velvet_skies@reads.net", UserRole::Reader, "1996-07-17", true, true, "AU", "Bookmarks enthusiast with a passion for intricate worldbuilding and hurt/comfort.", true),
        ("40000000-0000-0000-0000-000000000006", "silent_archivist", "archivist@library.org", UserRole::Reader, "1987-01-25", true, true, "NL", "Curating long-form reading lists and bookmark collections.", true),
        // Under 18 accounts (~35%)
        ("40000000-0000-0000-0000-000000000007", "aurora_voyager", "aurora@fandom.space", UserRole::Reader, "2010-09-12", false, false, "US", "High school student and fan of anime, superhero comics, and magical fantasy.", true),
        ("40000000-0000-0000-0000-000000000008", "retro_glitch", "glitch@pixel.dev", UserRole::Reader, "2011-04-03", false, false, "GB", "Pixel art enthusiast, gamer, and reader of general fantasy adventures.", true),
        ("40000000-0000-0000-0000-000000000009", "lunar_echo", "lunar@starlight.me", UserRole::Reader, "2012-01-20", false, false, "SE", "Young reader exploring the Harry Potter and Percy Jackson universes.", true),
        ("40000000-0000-0000-0000-000000000010", "solar_flare99", "solar@sunspot.net", UserRole::Reader, "2010-11-28", false, false, "US", "Shonen anime and fantasy adventure reader.", false),
    ];

    for (uid, uname, email, role, dob, age_ver, adult_en, ccode, bio, likes_pub) in users {
        let user_id = Uuid::parse_str(uid)?;
        sqlx::query(
            "INSERT INTO users (id, username, email, email_verified_at, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, likes_list_public, reading_history_enabled, reading_list_public, reading_speed_wpm, created_at, updated_at)
             VALUES ($1, $2, $3, NOW(), $4, $5::DATE, $6, $7, $8, \x27active\x27, $9, $10, TRUE, TRUE, 220, NOW() - INTERVAL \x2745 days\x27, NOW())
             ON CONFLICT DO NOTHING"
        )
        .bind(user_id)
        .bind(uname)
        .bind(email)
        .bind(role)
        .bind(dob)
        .bind(age_ver)
        .bind(adult_en)
        .bind(ccode)
        .bind(bio)
        .bind(likes_pub)
        .execute(&pool)
        .await?;

        sqlx::query(
            "INSERT INTO user_identities (id, user_id, provider, provider_sub_id, provider_email, password_hash, created_at, updated_at)
             VALUES ($1, $2, \x27email\x27, $3, $3, $4, NOW(), NOW())
             ON CONFLICT DO NOTHING"
        )
        .bind(Uuid::new_v4())
        .bind(user_id)
        .bind(email)
        .bind(&default_pwd_hash)
        .execute(&pool)
        .await?;
    }

    // 3. Insert Scoped Tags (Characters & Relationships)
    println!("🏷️  Seeding Scoped Tags & Characters...");
    let sw_fandom = Uuid::parse_str("11111111-1111-1111-1111-111111111111")?;
    let hp_fandom = Uuid::parse_str("22222222-2222-2222-2222-222222222222")?;
    let lotr_fandom = Uuid::parse_str("33333333-3333-3333-3333-333333333333")?;
    let mcu_fandom = Uuid::parse_str("44444444-4444-4444-4444-444444444444")?;
    let dc_fandom = Uuid::parse_str("55555555-5555-5555-5555-555555555555")?;
    let trek_fandom = Uuid::parse_str("77777777-7777-7777-7777-777777777777")?;
    let avatar_fandom = Uuid::parse_str("99999999-9999-9999-9999-999999999999")?;
    let anime_fandom = Uuid::parse_str("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")?;

    let characters = vec![
        // Star Wars
        (
            "a1111111-0000-0000-0000-000000000001",
            sw_fandom,
            "Luke Skywalker",
            "luke-skywalker",
        ),
        (
            "a1111111-0000-0000-0000-000000000002",
            sw_fandom,
            "Leia Organa",
            "leia-organa",
        ),
        (
            "a1111111-0000-0000-0000-000000000003",
            sw_fandom,
            "Anakin Skywalker",
            "anakin-skywalker",
        ),
        (
            "a1111111-0000-0000-0000-000000000004",
            sw_fandom,
            "Padmé Amidala",
            "padme-amidala",
        ),
        (
            "a1111111-0000-0000-0000-000000000005",
            sw_fandom,
            "Obi-Wan Kenobi",
            "obi-wan-kenobi",
        ),
        (
            "a1111111-0000-0000-0000-000000000006",
            sw_fandom,
            "Ahsoka Tano",
            "ahsoka-tano",
        ),
        // Harry Potter
        (
            "a2222222-0000-0000-0000-000000000001",
            hp_fandom,
            "Hermione Granger",
            "hermione-granger",
        ),
        (
            "a2222222-0000-0000-0000-000000000002",
            hp_fandom,
            "Harry Potter",
            "harry-potter",
        ),
        (
            "a2222222-0000-0000-0000-000000000003",
            hp_fandom,
            "Ron Weasley",
            "ron-weasley",
        ),
        (
            "a2222222-0000-0000-0000-000000000004",
            hp_fandom,
            "Draco Malfoy",
            "draco-malfoy",
        ),
        // LOTR
        (
            "a3333333-0000-0000-0000-000000000001",
            lotr_fandom,
            "Aragorn",
            "aragorn",
        ),
        (
            "a3333333-0000-0000-0000-000000000002",
            lotr_fandom,
            "Legolas",
            "legolas",
        ),
        (
            "a3333333-0000-0000-0000-000000000003",
            lotr_fandom,
            "Gimli",
            "gimli",
        ),
        (
            "a3333333-0000-0000-0000-000000000004",
            lotr_fandom,
            "Frodo Baggins",
            "frodo-baggins",
        ),
        (
            "a3333333-0000-0000-0000-000000000005",
            lotr_fandom,
            "Samwise Gamgee",
            "samwise-gamgee",
        ),
        // MCU
        (
            "a4444444-0000-0000-0000-000000000001",
            mcu_fandom,
            "Tony Stark",
            "tony-stark",
        ),
        (
            "a4444444-0000-0000-0000-000000000002",
            mcu_fandom,
            "Peter Parker",
            "peter-parker",
        ),
        (
            "a4444444-0000-0000-0000-000000000003",
            mcu_fandom,
            "Steve Rogers",
            "steve-rogers",
        ),
        // DC
        (
            "a5555555-0000-0000-0000-000000000001",
            dc_fandom,
            "Bruce Wayne",
            "bruce-wayne",
        ),
        (
            "a5555555-0000-0000-0000-000000000002",
            dc_fandom,
            "Clark Kent",
            "clark-kent",
        ),
        // Star Trek
        (
            "a7777777-0000-0000-0000-000000000001",
            trek_fandom,
            "James T. Kirk",
            "james-t-kirk",
        ),
        (
            "a7777777-0000-0000-0000-000000000002",
            trek_fandom,
            "Spock",
            "spock",
        ),
        // Avatar
        (
            "a9999999-0000-0000-0000-000000000001",
            avatar_fandom,
            "Aang",
            "aang",
        ),
        (
            "a9999999-0000-0000-0000-000000000002",
            avatar_fandom,
            "Zuko",
            "zuko",
        ),
        (
            "a9999999-0000-0000-0000-000000000003",
            avatar_fandom,
            "Katara",
            "katara",
        ),
        // Anime & Manga
        (
            "aaaaaaaa-0000-0000-0000-000000000001",
            anime_fandom,
            "Izuku Midoriya",
            "izuku-midoriya",
        ),
        (
            "aaaaaaaa-0000-0000-0000-000000000002",
            anime_fandom,
            "Katsuki Bakugo",
            "katsuki-bakugo",
        ),
    ];

    for (tid, fid, cname, slug) in characters {
        let tag_id = Uuid::parse_str(tid)?;
        sqlx::query(
            "INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical)
             VALUES ($1, $2, \x27character\x27, $3, $4, TRUE)
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(tag_id)
        .bind(fid)
        .bind(cname)
        .bind(slug)
        .execute(&pool)
        .await?;
    }

    let relationships = vec![
        (
            "b1111111-0000-0000-0000-000000000001",
            sw_fandom,
            "Anakin Skywalker/Padmé Amidala",
            "anakin-skywalker-padme-amidala",
        ),
        (
            "b2222222-0000-0000-0000-000000000001",
            hp_fandom,
            "Harry Potter & Hermione Granger",
            "harry-potter-and-hermione-granger",
        ),
        (
            "b3333333-0000-0000-0000-000000000001",
            lotr_fandom,
            "Legolas & Gimli",
            "legolas-and-gimli",
        ),
        (
            "b4444444-0000-0000-0000-000000000001",
            mcu_fandom,
            "Peter Parker & Tony Stark",
            "peter-parker-and-tony-stark",
        ),
        (
            "baaaaaaa-0000-0000-0000-000000000001",
            anime_fandom,
            "Katsuki Bakugo/Izuku Midoriya",
            "katsuki-bakugo-izuku-midoriya",
        ),
    ];

    for (tid, fid, rname, slug) in relationships {
        let tag_id = Uuid::parse_str(tid)?;
        sqlx::query(
            "INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical)
             VALUES ($1, $2, 'relation', $3, $4, TRUE)
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(tag_id)
        .bind(fid)
        .bind(rname)
        .bind(slug)
        .execute(&pool)
        .await?;
    }
    // 4. Insert Series
    println!("📚 Seeding Series...");
    let s1_id = Uuid::parse_str("51111111-0000-0000-0000-000000000001")?;
    let s2_id = Uuid::parse_str("52222222-0000-0000-0000-000000000002")?;
    let s3_id = Uuid::parse_str("53333333-0000-0000-0000-000000000003")?;

    sqlx::query("INSERT INTO series (id, title, summary) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(s1_id).bind("The Hogwarts Grimoires")
        .bind("A comprehensive study of lost arcane rituals, hidden chambers, and secret magical histories throughout the centuries at Hogwarts.")
        .execute(&pool).await?;

    sqlx::query("INSERT INTO series (id, title, summary) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(s2_id).bind("Tales of the Undying Lands")
        .bind("Chronicling the journeys of the Fellowship across the Third and Fourth Ages of Middle-earth, through hardship, valor, and enduring brotherhood.")
        .execute(&pool).await?;

    sqlx::query("INSERT INTO series (id, title, summary) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(s3_id).bind("Chronicles of the Multiverse")
        .bind("An expansive crossover anthology exploring dimensional rifts, quantum anomalies, and the heroes standing at the brink of cosmic collapse.")
        .execute(&pool).await?;

    let author_scribe = Uuid::parse_str("30000000-0000-0000-0000-000000000001")?;
    let author_velvet = Uuid::parse_str("30000000-0000-0000-0000-000000000002")?;
    let author_shadow = Uuid::parse_str("30000000-0000-0000-0000-000000000003")?;
    let author_quill = Uuid::parse_str("30000000-0000-0000-0000-000000000004")?;
    let author_quantum = Uuid::parse_str("30000000-0000-0000-0000-000000000005")?;
    let author_midnight = Uuid::parse_str("30000000-0000-0000-0000-000000000006")?;
    let author_main = Uuid::parse_str("10000000-0000-0000-0000-000000000003")?;

    sqlx::query(
        "INSERT INTO series_authors (series_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(s1_id)
    .bind(author_quill)
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO series_authors (series_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(s2_id)
    .bind(author_midnight)
    .execute(&pool)
    .await?;
    sqlx::query(
        "INSERT INTO series_authors (series_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(s3_id)
    .bind(author_quantum)
    .execute(&pool)
    .await?;

    // 5. Seed Substantial Multi-Chapter Works
    println!("📖 Seeding 10 Long-Form Works & Rich Chapters...");

    // Work 1: Echoes of the Force (Star Wars - General, Complete, 3 Chapters)
    let w1_id = Uuid::parse_str("c1111111-0000-0000-0000-000000000001")?;
    seed_work(&pool, w1_id, "Echoes of the Force", "echoes-of-the-force",
        "Following the Battle of Endor, Luke journeys to the forgotten Jedi enclave on Ossus to recover sacred holocrons. Along the way, he encounters echoes of ancient masters and uncovers a forgotten prophecy regarding balance.",
        Some("A celebration of hope, philosophical exploration, and rebuilding the Jedi with empathy."),
        ContentRating::General, 5420, 3, 142, CompletionStatus::Complete).await?;
    link_author(&pool, w1_id, author_scribe, true).await?;
    link_author(&pool, w1_id, author_main, false).await?;
    link_fandom(&pool, w1_id, sw_fandom).await?;
    link_global_tags(&pool, w1_id, &["gen", "found-family", "no-warnings-apply"]).await?;
    link_scoped_tags(
        &pool,
        w1_id,
        &[
            "a1111111-0000-0000-0000-000000000001",
            "a1111111-0000-0000-0000-000000000002",
            "a1111111-0000-0000-0000-000000000005",
        ],
    )
    .await?;

    let ch1_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w1_id, ch1_1_id, 1, "The Ruins of Ossus", 1820,
        &generate_chapter_html("The twin suns had already dipped below the jagged peaks of Mount Knell when the shuttle touched down on the petrified plains of Ossus. Luke Skywalker lowered the ramp and stepped out into the dry, whistling wind.",
            &[
                "For thousands of years, Ossus had stood as the beacon of scholarship for the ancient Jedi Order. Long before the Clone Wars and the rise of Palpatine, scholars here cataloged the mysteries of the cosmic Force.",
                "Luke reached out with his senses. The world was quiet, but beneath the blanket of dust lay a resonant humming — like crystal chimes echoing through an abandoned cathedral.",
                "R2-D2 trilled a nervous series of chirps from the foot of the landing gear, scanning the horizon for seismic anomalies.",
                "\"I feel it too, Artoo,\" Luke said softly, adjusting the collar of his black cloak. \"We are not alone here. The memories of this place are still alive.\"",
                "Descending into the grand atrium of the Great Library, Luke discovered a vault sealed by a harmonic Force lock. Rather than using strength, he closed his eyes and breathed in harmony with the stones, letting his awareness flow through the millennia.",
                "With a soft mechanical sigh, the ancient doors parted, revealing rows of glowing kyber holocrons undisturbed by the Empire."
            ]),
        Some("Welcome to the first chapter! Hope you enjoy this deep dive into Jedi archaeology."), None).await?;

    let ch1_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w1_id, ch1_2_id, 2, "Whispers in the Kyber", 1750,
        &generate_chapter_html("The holocrons glowed with a crystalline turquoise hue as Luke knelt before the grand lectern in the heart of the archives.",
            &[
                "The air smelled of ozone and powdered granite. As Luke activated the primary gatekeeper, the holographic visage of Master Vodo-Siosk Baas materialized in the air, his spectral robes billowing in phantom wind.",
                "\"Young Knight,\" the gatekeeper spoke with the weight of centuries. \"You carry the mark of great loss, yet your heart remains anchored in compassion. Why do you seek the codices of the old Republic?\"",
                "\"I seek to understand what went wrong,\" Luke answered truthfully. \"The old Order severed attachments and hid from emotion. I want to build a school where love is not a path to darkness, but an anchor of strength.\"",
                "The gatekeeper bowed its head in quiet contemplation. \"The code was written by mortals in fear of their own shadows. Truth belongs to those who dare to walk through the fire without losing their humanity.\"",
                "For hours, master and student conversed across the gulf of time, transcribing lost techniques of healing, meditation, and star-navigation."
            ]),
        None, Some("Next chapter concludes the expedition with an unexpected discovery.")).await?;

    let ch1_3_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w1_id, ch1_3_id, 3, "The Foundation Stone", 1850,
        &generate_chapter_html("Dawn broke over Ossus with a cascade of amber light, illuminating the vast stone terraces that had once hosted thousands of younglings.",
            &[
                "With the holocrons safely secured aboard the shuttle, Luke stood atop the library promontory. In his palm rested a small, unrefined shard of pure Ilum crystal — a gift left behind by generations past.",
                "He felt the presence of Obi-Wan and Yoda, faint yet warm, like the warmth of a hearth in winter.",
                "\"The future is not written in stone,\" Luke whispered to the wind. \"It is built by every choice we make to protect those who cannot protect themselves.\"",
                "R2-D2 sounded an affirmative whistle, powering the thrusters as the ship ascended into orbit, bound for the new academy on Yavin IV."
            ]),
        None, Some("Thank you all for reading this journey! Leave your thoughts in the reviews.")).await?;

    // Work 2: The Coruscant Conspiracy (Star Wars - Teen, In Progress, 2 Chapters)
    let w2_id = Uuid::parse_str("c2222222-0000-0000-0000-000000000002")?;
    seed_work(&pool, w2_id, "The Coruscant Conspiracy", "the-coruscant-conspiracy",
        "During the height of the Clone Wars, Senator Padmé Amidala uncovers a covert financial syndicate funneling credits from Republic shipyards to unknown deep-space sectors. Alongside Anakin, she navigates the perilous underworld of Coruscant.",
        Some("A political thriller infused with romance, investigative intrigue, and the moral complexities of wartime democracy."),
        ContentRating::Teen, 3850, 2, 98, CompletionStatus::InProgress).await?;
    link_author(&pool, w2_id, author_velvet, true).await?;
    link_author(&pool, w2_id, author_shadow, false).await?;
    link_fandom(&pool, w2_id, sw_fandom).await?;
    link_global_tags(&pool, w2_id, &["f-m", "angst", "slow-burn"]).await?;
    link_scoped_tags(
        &pool,
        w2_id,
        &[
            "a1111111-0000-0000-0000-000000000003",
            "a1111111-0000-0000-0000-000000000004",
            "b1111111-0000-0000-0000-000000000001",
        ],
    )
    .await?;

    let ch2_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w2_id, ch2_1_id, 1, "Shadows in the Rotunda", 1950,
        &generate_chapter_html("Rain streaked the viewport of Padmé Amidala\x27s Senate apartment, distorting the endless lines of speeder traffic that coursed through the neon valleys of Coruscant.",
            &[
                "The datapad on her desk contained financial ledgers that should never have existed. Millions of credits earmarked for outer rim refugee relief were vanishing into shadow corporations registered in the Banking Clan\x27s private vaults.",
                "\"If Bail sees these figures,\" Padmé murmured to herself, tapping a finger against the crystal display, \"it will confirm our worst fears. Someone high in the Chancellor\x27s inner circle is playing both sides.\"",
                "The door chime sounded with a familiar sequence. Padmé cleared the screen before pressing the door release.",
                "Anakin Skywalker stepped into the apartment, the scent of rain and ozone clinging to his leather tunic. His golden gaze softened the moment he saw her, though the fatigue of three months on the siege lines of the Outer Rim was etched into every line of his face.",
                "\"You\x27re working late again, Senator,\" he said softly, closing the door behind him."
            ]),
        Some("Chapter 1 kicks off the conspiracy! Enjoy."), None).await?;

    let ch2_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w2_id, ch2_2_id, 2, "Level 1313", 1900,
        &generate_chapter_html("Disguised in heavy spacer cloaks, Padmé and Anakin descended through the smog-choked layers of the underworld to Level 1313.",
            &[
                "The lower levels of Coruscant never saw the light of the sun. Giant neon holos advertising illicit stim-caf and black-market blaster modifications flickered against greasy steel pillars.",
                "\"Stay close,\" Anakin murmured, his mechanical hand casually resting near the hilt of his lightsaber concealed beneath his duster. \"The locals here don\x27t care about Republic law, and they care even less about senators.\"",
                "\"I\x27m not helpless, Anakin,\" Padmé replied, her hand secure on the ELG-3A blaster tucked inside her belt.",
                "They met their informant, an elderly Sullustan accountant named Dreb, in the back room of a cantina smelling of fermented blue milk and burnt grease.",
                "\"The syndicate calls itself the Iron Coil,\" Dreb wheezed, handing over an encrypted holodrive. \"They are not building warships for the Republic or the Separatists. They are building something far worse.\""
            ]),
        None, Some("Chapter 3 coming soon! Leave comments below.")).await?;

    // Work 3: The Secret of the Restricted Section (Harry Potter - Teen, Complete, 2 Chapters)
    let w3_id = Uuid::parse_str("c3333333-0000-0000-0000-000000000003")?;
    seed_work(&pool, w3_id, "The Secret of the Restricted Section", "secret-of-the-restricted-section",
        "During their sixth year, Hermione discovers a hidden alcove behind the restricted section of the Hogwarts library containing journals written by the four founders. Alongside Harry, they decipher wards that protect ancient secrets.",
        Some("An atmospheric Hogwarts mystery full of ancient magic, puzzle solving, and deep friendship."),
        ContentRating::Teen, 3600, 2, 175, CompletionStatus::Complete).await?;
    link_author(&pool, w3_id, author_quill, true).await?;
    link_fandom(&pool, w3_id, hp_fandom).await?;
    link_series(&pool, s1_id, w3_id, 1).await?;
    link_global_tags(
        &pool,
        w3_id,
        &["gen", "alternate-universe", "no-warnings-apply"],
    )
    .await?;
    link_scoped_tags(
        &pool,
        w3_id,
        &[
            "a2222222-0000-0000-0000-000000000001",
            "a2222222-0000-0000-0000-000000000002",
            "b2222222-0000-0000-0000-000000000001",
        ],
    )
    .await?;

    let ch3_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w3_id, ch3_1_id, 1, "Dust and Runes", 1800,
        &generate_chapter_html("The library was completely deserted past midnight, save for the soft snoring of Madam Pince in her office and the steady tick of the astrological clock.",
            &[
                "Hermione Granger slipped beneath the silver velvet rope that partitioned the Restricted Section, her wand tip glowing with a low, focused *Lumos*.",
                "She had spent weeks analyzing the floor plans of the castle. According to the original parchment schematics preserved in the prefects\x27 records, the western wall of the library did not align with the Ravenclaw tower above it. There were six feet of unaccounted space.",
                "Running her fingers along the spine of *Magick Moste Evile*, she felt an odd vibration in the mortar behind the shelf.",
                "\"*Revelio Arcanum*,\" she whispered, tracing an intricate spiral with her vine wood wand.",
                "The stone groaned softly as an entire bookcase swung backward on silver hinges, revealing a spiral staircase winding down into the foundations of the castle."
            ]),
        Some("Book 1 of The Hogwarts Grimoires series."), None).await?;

    let ch3_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w3_id, ch3_2_id, 2, "The Chamber of Echoes", 1800,
        &generate_chapter_html("Harry followed Hermione down the winding stone stairs, his invisibility cloak draped over one arm.",
            &[
                "The chamber below was circular, lit by perpetual blue flames in bronze braziers. In the center of the room stood four stone desks, each carved with the crest of a founder.",
                "On Rowena Ravenclaw\x27s desk lay an open journal written in Old English runes that glowed with faint silver ink.",
                "\"Harry, look at this,\" Hermione breathed, her eyes wide with scholarly excitement. \"They didn\x27t just build Hogwarts as a school. They built it as a sanctuary to preserve magical knowledge during the witch hunts.\"",
                "Harry touched the edge of the stone table. As he did, a wave of ancient warmth washed over him, filling the chamber with the harmonious choir of founder enchantments.",
                "\"We have to protect this,\" Harry said firmly. \"Whatever happens in the war ahead, this knowledge belongs to future generations.\""
            ]),
        None, Some("Thanks for reading book 1! Book 2 is already in progress.")).await?;

    // Work 4: Alchemy and Ancient Runes (Harry Potter - Teen, In Progress, 2 Chapters)
    let w4_id = Uuid::parse_str("c4444444-0000-0000-0000-000000000004")?;
    seed_work(&pool, w4_id, "Alchemy and Ancient Runes", "alchemy-and-ancient-runes",
        "Book 2 of The Hogwarts Grimoires. Following the discovery of the founders\x27 secret archives, Hermione and Harry begin decoding the alchemical formulas of Nicolas Flamel.",
        Some("Exploring magical theory, spell crafting, and friendship."),
        ContentRating::Teen, 3200, 2, 84, CompletionStatus::InProgress).await?;
    link_author(&pool, w4_id, author_quill, true).await?;
    link_fandom(&pool, w4_id, hp_fandom).await?;
    link_series(&pool, s1_id, w4_id, 2).await?;
    link_global_tags(&pool, w4_id, &["gen", "fluff"]).await?;
    link_scoped_tags(
        &pool,
        w4_id,
        &[
            "a2222222-0000-0000-0000-000000000001",
            "a2222222-0000-0000-0000-000000000002",
        ],
    )
    .await?;

    let ch4_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w4_id, ch4_1_id, 1, "The Philosopher\x27s Ledger", 1600,
        &generate_chapter_html("The common room fire crackled warmly as snow drifted against the high gothic windows of Gryffindor Tower.",
            &[
                "Spread across the low oak table were dozens of parchment rubbings Hermione had taken from the founders\x27 vault.",
                "\"Flamel wasn\x27t the only one who understood the transmutation of life essence,\" Hermione explained, pointing to a diagram of interlocking geometric circles.",
                "Harry leaned in, sipping hot pumpkin juice. \"You mean someone else could make a stone?\"",
                "\"Not a stone,\" Hermione smiled with quiet intensity. \"A crucible. A vessel capable of purifying any curse or toxic residue from magical blood.\""
            ]),
        None, None).await?;

    let ch4_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w4_id, ch4_2_id, 2, "Experiments in the Dungeon", 1600,
        &generate_chapter_html("The disused potions lab in the third dungeon corridor was damp and smelled of dried valerian root and brimstone.",
            &[
                "With a cauldron simmering gently over a bluebell flame, Hermione carefully measured crushed moonstone into the mixture.",
                "The vapor rose in shimmering opalescent spirals, illuminating the stone arches in soft iridescence.",
                "\"It worked!\" she whispered, watching the solution stabilize into a crystal-clear elixir.",
                "\"One step closer to unlocking the founders\x27 ultimate warding array,\" Harry grinned."
            ]),
        None, Some("Next chapter will dive into practical warding tests.")).await?;

    // Work 5: Quantum Resonance (MCU - Mature 18+, Abandoned, 3 Chapters)
    let w5_id = Uuid::parse_str("c5555555-0000-0000-0000-000000000005")?;
    seed_work(&pool, w5_id, "Quantum Resonance", "quantum-resonance",
        "An experiment with the Tesseract in an alternate timeline causes a catastrophic dimensional rupture across New York City. Tony Stark and Peter Parker must survive the reality-bending fallout while facing dangerous timeline anomalies.",
        Some("Dark alternate timeline fic exploring physics anomalies, intense battles, and survival."),
        ContentRating::Mature, 5100, 3, 112, CompletionStatus::Abandoned).await?;
    link_author(&pool, w5_id, author_quantum, true).await?;
    link_author(&pool, w5_id, author_main, false).await?;
    link_fandom(&pool, w5_id, mcu_fandom).await?;
    link_series(&pool, s3_id, w5_id, 1).await?;
    link_global_tags(
        &pool,
        w5_id,
        &["gen", "alternate-universe", "graphic-violence"],
    )
    .await?;
    link_scoped_tags(
        &pool,
        w5_id,
        &[
            "a4444444-0000-0000-0000-000000000001",
            "a4444444-0000-0000-0000-000000000002",
            "b4444444-0000-0000-0000-000000000001",
        ],
    )
    .await?;

    let ch5_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w5_id, ch5_1_id, 1, "The Fracture Point", 1700,
        &generate_chapter_html("The air inside Stark Tower\x27s subterranean particle lab tasted like ionized zinc and burning copper.",
            &[
                "\"FRIDAY, dump the containment coils!\" Tony Stark shouted over the deafening siren, his hands flying across the holographic terminal.",
                "\"Warning, Boss. Quantum variance is at four hundred percent and climbing. Temporal shielding has collapsed.\"",
                "A beam of iridescent cerulean energy punched through the ceiling, splitting the New York skyline into fractured, kaleidoscope shards of alternate realities.",
                "Across town in Queens, Peter Parker\x27s spider-sense went from a gentle prickle to a white-hot spike behind his eyes.",
                "Looking out his bedroom window, Peter watched the clouds turn ultraviolet as gravity inverted across Midtown."
            ]),
        Some("Rated Mature for intense disaster sequences and graphic destruction."), None).await?;

    let ch5_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w5_id, ch5_2_id, 2, "Shattered Manhattan", 1700,
        &generate_chapter_html("The streets of Manhattan were frozen in temporal stasis, cars suspended three feet in the air like toys in amber.",
            &[
                "Tony navigated through the silence in the Mark 85 armor, his HUD flashing red with quantum radiation warnings.",
                "\"Kid! Peter! Can you hear me on this channel?\"",
                "A web-line shot out from the side of the Chrysler Building, catching a piece of falling masonry before it crushed a group of stasis-locked civilians.",
                "\"Mr. Stark! I\x27m here! But physics isn\x27t working right — I just jumped and landed twenty seconds in the past!\"",
                "Tony landed beside him with a heavy metallic thud. \"Welcome to the multiverse, kid. Let\x27s fix it before everything unravels.\""
            ]),
        None, None).await?;

    let ch5_3_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w5_id, ch5_3_id, 3, "Echoes of the Machine", 1700,
        &generate_chapter_html("Deep within the core of the fractured reactor, a shadow form emerged from the quantum singularity.",
            &[
                "The entity spoke with a chorus of a thousand voices, shifting between versions of Tony that had failed across endless parallel worlds.",
                "\"You cannot seal what was destined to break, Anthony Stark.\"",
                "Tony primed the repulsors with maximum overload. \"Watch me.\""
            ]),
        None, Some("[Note: Author is placing this fic on indefinite hiatus. Thank you for reading.]")).await?;

    // Work 6: Tales of the Undying Lands (LOTR - General, Complete, 2 Chapters)
    let w6_id = Uuid::parse_str("c6666666-0000-0000-0000-000000000006")?;
    seed_work(&pool, w6_id, "Tales of the Undying Lands", "tales-of-the-undying-lands",
        "In the Fourth Age, Legolas and Gimli journey south through the glittering caves of Aglarond and the golden woods of Ithilien, celebrating the enduring bond forged in the fires of the War of the Ring.",
        Some("A lyrical and heartfelt celebration of Tolkien\x27s greatest friendship."),
        ContentRating::General, 3400, 2, 210, CompletionStatus::Complete).await?;
    link_author(&pool, w6_id, author_midnight, true).await?;
    link_fandom(&pool, w6_id, lotr_fandom).await?;
    link_series(&pool, s2_id, w6_id, 1).await?;
    link_global_tags(&pool, w6_id, &["gen", "found-family", "hurt-comfort"]).await?;
    link_scoped_tags(
        &pool,
        w6_id,
        &[
            "a3333333-0000-0000-0000-000000000002",
            "a3333333-0000-0000-0000-000000000003",
            "b3333333-0000-0000-0000-000000000001",
        ],
    )
    .await?;

    let ch6_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w6_id, ch6_1_id, 1, "The Singing Caverns of Aglarond", 1700,
        &generate_chapter_html("The crystal caverns beneath the Hornburg whispered with the melody of subterranean waters flowing over calcite and alabaster.",
            &[
                "Gimli held the torch aloft, illuminating arches of pure translucent quartz that soared into vaulted stone ceilings.",
                "\"Look here, Legolas!\" the dwarf proclaimed with booming pride. \"No axe of dwarven craft has scarred these halls. We carve only pathways for the light to dance upon the gems!\"",
                "The elf walked lightly across the stone floor, his keen eyes catching every refraction of emerald and sapphire in the torchlight.",
                "\"It is wondrous, Gimli,\" Legolas said softly, a smile touching his fair face. \"You spoke true at the gates of Helm\x27s Deep. Stone has its own voice, no less melodious than the trees of Greenwood.\"",
                "The two friends sat together by the pool of still water, sharing memories of the long road to Mordor and the companions who had brought peace to the world."
            ]),
        Some("A peaceful tale of friendship in the Fourth Age."), None).await?;

    let ch6_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w6_id, ch6_2_id, 2, "The Shores of the Western Sea", 1700,
        &generate_chapter_html("Years turned to decades, and the peace of King Elessar blossomed across all the lands of Gondor and Arnor.",
            &[
                "At last, by the grey shores of the Gulf of Lune, a grey ship built of mallorn wood swayed gently with the tide.",
                "Legolas stood at the helm, looking toward the far western horizon where the sea met the sky in a line of pearl and silver.",
                "Gimli boarded beside him, his beard white as snow, yet his eyes bright with the unyielding spirit of the mountain folk.",
                "\"To the Undying Lands, master Elf?\" Gimli asked, adjusting his helm.",
                "\"To the West, dear friend,\" Legolas smiled. \"Where our brothers await us.\""
            ]),
        None, Some("The ship sailed into the sunset. Thank you for reading.")).await?;

    // Work 7: Midnight in Gotham (DC - Mature 18+, In Progress, 2 Chapters)
    let w7_id = Uuid::parse_str("c7777777-0000-0000-0000-000000000007")?;
    seed_work(&pool, w7_id, "Midnight in Gotham", "midnight-in-gotham",
        "A string of high-tech assassinations across Gotham\x27s financial elite forces Batman to collaborate with an undercover reporter from Metropolis. Deep atmospheric noir with gritty detective work.",
        Some("Classic detective noir with high stakes and Gotham atmosphere."),
        ContentRating::Mature, 3500, 2, 89, CompletionStatus::InProgress).await?;
    link_author(&pool, w7_id, author_shadow, true).await?;
    link_fandom(&pool, w7_id, dc_fandom).await?;
    link_global_tags(&pool, w7_id, &["gen", "angst", "graphic-violence"]).await?;
    link_scoped_tags(
        &pool,
        w7_id,
        &[
            "a5555555-0000-0000-0000-000000000001",
            "a5555555-0000-0000-0000-000000000002",
        ],
    )
    .await?;

    let ch7_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w7_id, ch7_1_id, 1, "Gargoyles and Gunfire", 1750,
        &generate_chapter_html("Fog rolled off Gotham Harbor like cold steam, coating the gargoyles of Robinson Plaza in greasy black grime.",
            &[
                "Batman crouched on the ledge, his cowl\x27s thermal sensors tracking three figures moving across the rooftop of Wayne Enterprises\x27 logistics hub.",
                "The sniper rifle they carried wasn\x27t standard street hardware. It was military-grade cryogenic ordnance stolen from a covert military convoy.",
                "With a snap of the bat-grapple, the Dark Knight descended into the gloom, taking out the spotter before the rifle could find its mark.",
                "A flash of red cape in the upper atmosphere told him he wasn\x27t the only one investigating the shipment."
            ]),
        None, None).await?;

    let ch7_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w7_id, ch7_2_id, 2, "The Daily Planet Connection", 1750,
        &generate_chapter_html("Clark Kent sat across from Bruce Wayne in the dim corner of the Diamond District coffee shop.",
            &[
                "\"The supply chain leads to LexCorp dummy corporations in Markovia,\" Clark whispered, passing over an encrypted dossier.",
                "\"I know,\" Bruce replied without looking up from his espresso. \"I bought three of them this morning.\"",
                "Clark gave a wry shake of his head. \"It must be nice solving international conspiracies with a checkbook.\"",
                "\"The checkbook only opens the door, Clark. We still have to kick it down.\""
            ]),
        None, Some("Chapter 3 will feature the waterfront warehouse raid.")).await?;

    // Work 8: Crimson Bonds & Celestial Flames (Anime - Explicit 18+, Complete, 2 Chapters)
    let w8_id = Uuid::parse_str("c8888888-0000-0000-0000-000000000008")?;
    seed_work(&pool, w8_id, "Crimson Bonds & Celestial Flames", "crimson-bonds-celestial-flames",
        "Following a fierce joint agency raid on an underground villain syndicate, Izuku and Katsuki find shelter in an abandoned mountain retreat. High emotional tension and passion ignite as old rivalries turn into fierce devotion.",
        Some("Explicit romance fic with intense emotional payoff and character vulnerability. Age verification required."),
        ContentRating::Explicit, 3900, 2, 245, CompletionStatus::Complete).await?;
    link_author(&pool, w8_id, author_velvet, true).await?;
    link_author(&pool, w8_id, author_scribe, false).await?;
    link_fandom(&pool, w8_id, anime_fandom).await?;
    link_global_tags(&pool, w8_id, &["m-m", "slow-burn", "angst"]).await?;
    link_scoped_tags(
        &pool,
        w8_id,
        &[
            "aaaaaaaa-0000-0000-0000-000000000001",
            "aaaaaaaa-0000-0000-0000-000000000002",
            "baaaaaaa-0000-0000-0000-000000000001",
        ],
    )
    .await?;

    let ch8_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w8_id, ch8_1_id, 1, "The Storm Over the Ridge", 1950,
        &generate_chapter_html("Rain lashed the cedar siding of the abandoned lodge as Katsuki slammed the reinforced door shut against the howling gale.",
            &[
                "\"Damn storm,\" he cursed under his breath, dropping his gauntlets onto the timber floor with a heavy clatter.",
                "Izuku stood near the hearth, peeling off his waterlogged tactical vest. The green sparks of One For All were still flickering faintly along his forearms, residual adrenaline from their battle with the syndicate\x27s vanguard.",
                "\"Are you hurt, Kacchan?\" Izuku asked, his voice soft in the dim, amber firelight.",
                "\"Stop looking at me like I\x27m made of glass, nerd,\" Katsuki growled, though there was no malice in his voice — only the raw, exhausting vulnerability of someone who had fought side by side with the only person who truly understood his soul.",
                "They stood in the quiet warmth of the fire, the distance between them closing with every breath."
            ]),
        Some("Welcome to the story! Rated Explicit for adult themes and mature romance."), None).await?;

    let ch8_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w8_id, ch8_2_id, 2, "Embers and Devotion", 1950,
        &generate_chapter_html("The fire crackled low in the hearth, casting long, dancing shadows across the cabin walls.",
            &[
                "The unspoken words of ten years hung between them in the quiet night air.",
                "Katsuki reached out, his calloused fingertips brushing against the scar on Izuku\x27s right shoulder with surprising tenderness.",
                "\"You always run ahead,\" Katsuki whispered, his crimson eyes locking onto Izuku\x27s with fierce, undeniable intensity.",
                "\"I\x27m not running anymore,\" Izuku answered, stepping into his embrace as the storm raged outside.",
                "In the warmth of the firelight, all barriers dissolved into passion, loyalty, and an unbreakable bond."
            ]),
        None, Some("Thank you for reading this passionate fic! Don\x27t forget to like and comment.")).await?;

    // Work 9: The Dragons of the Sun Warriors (Avatar - General, In Progress, 2 Chapters)
    let w9_id = Uuid::parse_str("c9999999-0000-0000-0000-000000000009")?;
    seed_work(&pool, w9_id, "The Dragons of the Sun Warriors", "the-dragons-of-the-sun-warriors",
        "A deeper exploration of Aang and Zuko\x27s pilgrimage to the ancient Sun Warrior civilization, exploring the spiritual origins of firebending as energy and life rather than rage and destruction.",
        Some("Spiritual worldbuilding and martial arts philosophy."),
        ContentRating::General, 3100, 2, 134, CompletionStatus::InProgress).await?;
    link_author(&pool, w9_id, author_main, true).await?;
    link_fandom(&pool, w9_id, avatar_fandom).await?;
    link_global_tags(&pool, w9_id, &["gen", "found-family", "no-warnings-apply"]).await?;
    link_scoped_tags(
        &pool,
        w9_id,
        &[
            "a9999999-0000-0000-0000-000000000001",
            "a9999999-0000-0000-0000-000000000002",
        ],
    )
    .await?;

    let ch9_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w9_id, ch9_1_id, 1, "The Eternal Flame", 1550,
        &generate_chapter_html("The ancient stone steps of the Sun Warrior ziggurat rose high above the canopy of the primeval jungle.",
            &[
                "Zuko carried the sacred piece of the first fire in his cupped hands, feeling the gentle, rhythmic heartbeat of the flame.",
                "\"It feels alive,\" Zuko remarked to Aang, who was walking beside him with his glider staff.",
                "\"It is alive,\" Aang replied. \"Fire isn\x27t just heat. It\x27s life, it\x27s breath, it\x27s the spark of the sun inside every living creature.\"",
                "As they reached the summit, the twin caves of the masters Ran and Shaw yawned open before them."
            ]),
        None, None).await?;

    let ch9_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w9_id, ch9_2_id, 2, "The Dragon Dance", 1550,
        &generate_chapter_html("The two great masters circled into the open sky, their scales shimmering with rainbow iridescent light.",
            &[
                "Aang and Zuko moved in perfect synchronization, stepping through the ancient forms of the Dancing Dragon.",
                "As the dragons released a vortex of celestial multi-colored flames, Zuko felt the poison of his past rage wash away, replaced by the true harmony of fire.",
                "\"I understand now,\" Zuko smiled, fire blossoming gently in his hands. \"It\x27s energy and life.\""
            ]),
        None, Some("More chapters exploring post-war Fire Nation restoration coming soon!")).await?;

    // Work 10: Starlight Horizon (Star Trek - Teen, In Progress, 2 Chapters)
    let w10_id = Uuid::parse_str("caaaaaaa-0000-0000-0000-000000000010")?;
    seed_work(&pool, w10_id, "Starlight Horizon", "starlight-horizon",
        "The USS Enterprise encounters a spatial anomaly on the rim of the Beta Quadrant that projects holographic echoes of extinct civilizations. Kirk and Spock must decipher the message before the anomaly collapses.",
        Some("Classic TOS exploration, philosophy, and optimism."),
        ContentRating::Teen, 3300, 2, 78, CompletionStatus::InProgress).await?;
    link_author(&pool, w10_id, author_scribe, true).await?;
    link_fandom(&pool, w10_id, trek_fandom).await?;
    link_global_tags(
        &pool,
        w10_id,
        &["gen", "alternate-universe", "no-warnings-apply"],
    )
    .await?;
    link_scoped_tags(
        &pool,
        w10_id,
        &[
            "a7777777-0000-0000-0000-000000000001",
            "a7777777-0000-0000-0000-000000000002",
        ],
    )
    .await?;

    let ch10_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w10_id, ch10_1_id, 1, "The Beacon on the Rim", 1650,
        &generate_chapter_html("The bridge of the Enterprise hummed with the steady pulse of the warp engines as stars streaked across the main viewer.",
            &[
                "\"Captain,\" Spock looked up from his sensor hood. \"I am detecting an electromagnetic pulse of unprecedented complexity originating from sector four-two.\"",
                "\"A signal, Spock? Or a natural phenomenon?\" Kirk asked, leaning forward in the command chair.",
                "\"It appears to be mathematical poetry, Captain. A language constructed entirely of prime harmonic sequences.\"",
                "\"Set course, Mr. Sulu. Warp factor four. Let\x27s see what they have to say.\""
            ]),
        None, None).await?;

    let ch10_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w10_id, ch10_2_id, 2, "Harmonics of Eternity", 1650,
        &generate_chapter_html("The Enterprise dropped out of warp facing a colossal ring of crystalline alloy orbiting a dying red star.",
            &[
                "As the ship approached, the structure lit up with thousands of sapphire light arrays, broadcasting a vast archive of scientific knowledge.",
                "\"They knew their star was dying,\" Kirk realized quietly. \"They built a library for anyone who might come after.\"",
                "\"Fascinating,\" Spock agreed. \"A monument to the enduring pursuit of knowledge across the cosmos.\""
            ]),
        None, Some("Chapter 3 will feature the landing party exploration.")).await?;

    // Work 11: Starlight Over Hogwarts (Star Wars x Harry Potter Crossover - General, Complete)
    let w11_id = Uuid::parse_str("c1111111-0000-0000-0000-000000000011")?;
    seed_work(&pool, w11_id, "Starlight Over Hogwarts", "starlight-over-hogwarts",
        "When an ancient Force rift opens beneath the Hogwarts library, Luke Skywalker and Hermione Granger must decode two intertwined traditions of wonder before the rift collapses.",
        Some("A cozy, adventurous crossover bridging Jedi philosophy and wizarding scholarship."),
        ContentRating::General, 3800, 2, 118, CompletionStatus::Complete).await?;
    link_author(&pool, w11_id, author_scribe, true).await?;
    link_fandom(&pool, w11_id, sw_fandom).await?;
    link_fandom(&pool, w11_id, hp_fandom).await?;
    link_global_tags(
        &pool,
        w11_id,
        &["gen", "alternate-universe", "no-warnings-apply"],
    )
    .await?;
    link_scoped_tags(
        &pool,
        w11_id,
        &[
            "a1111111-0000-0000-0000-000000000001",
            "a2222222-0000-0000-0000-000000000001",
        ],
    )
    .await?;

    let ch11_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w11_id, ch11_1_id, 1, "The Rift in the Stacks", 1900,
        &generate_chapter_html("Warm lamplight flickered across towering shelves of parchment as Hermione paused beside a humming circle of pale blue light.",
            &[
                "\"This isn't a Portkey,\" Hermione murmured, smiling faintly in fascinated curiosity as a hooded traveler stepped calmly from the starlight.",
                "\"You're right,\" Luke replied gently, lowering his hood. \"It feels like a Force nexus—and your castle is alive with warmth and memory.\"",
                "Over two steaming mugs of tea, the Jedi Master and the Hogwarts scholar traded stories of ancient texts, quiet hope, and distant galaxies."
            ]),
        None, None).await?;

    let ch11_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w11_id, ch11_2_id, 2, "Two Traditions of Light", 1900,
        &generate_chapter_html("By dawn, the astronomy tower glowed with golden sunlight as runes and holocron equations aligned in harmony.",
            &[
                "\"Every world has its own name for the Force,\" Luke said softly, watching owls sweep peacefully over the lake.",
                "\"And every scholar hopes someone out there is listening,\" Hermione laughed warmly as the rift sealed cleanly into morning air."
            ]),
        None, None).await?;

    // Work 12: Rain Over Arkham (DC Universe - Teen, Complete, Dark Noir Detective)
    let w12_id = Uuid::parse_str("c1111111-0000-0000-0000-000000000012")?;
    seed_work(&pool, w12_id, "Rain Over Arkham", "rain-over-arkham",
        "Cold rain lashes Gotham's narrows as Bruce Wayne follows a trail of encrypted ledgers and vanished witnesses toward a conspiracy buried beneath Arkham's old foundations.",
        Some("Atmospheric detective noir focused on deduction, tension, and Gotham's shadows."),
        ContentRating::Teen, 3400, 2, 104, CompletionStatus::Complete).await?;
    link_author(&pool, w12_id, author_shadow, true).await?;
    link_fandom(&pool, w12_id, dc_fandom).await?;
    link_global_tags(&pool, w12_id, &["gen", "angst", "no-warnings-apply"]).await?;
    link_scoped_tags(
        &pool,
        w12_id,
        &[
            "a5555555-0000-0000-0000-000000000001",
            "a5555555-0000-0000-0000-000000000002",
        ],
    )
    .await?;

    let ch12_1_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w12_id, ch12_1_id, 1, "Cold Ledger", 1700,
        &generate_chapter_html("Rain hammered the gargoyles above the narrows while shadows stretched across the soaked alleyways of Gotham.",
            &[
                "Bruce crouched beside the shattered lock, his pulse steady despite the warning whisper of footsteps above. Every clue pointed to an ambush.",
                "\"You found the ledger before the syndicate did,\" Clark said quietly over the encrypted comm, voice tight with urgent suspicion.",
                "\"They left a trap,\" Bruce replied grimly, tracing the dark ink through the gloom. \"Which means they are terrified of what is inside.\""
            ]),
        None, None).await?;

    let ch12_2_id = Uuid::new_v4();
    upload_chapter(&pool, &storage, w12_id, ch12_2_id, 2, "Foundations in Shadow", 1700,
        &generate_chapter_html("Beneath Arkham's flooded tunnels, emergency lamps cast sharp silhouettes against the stone walls.",
            &[
                "Suddenly the iron grate snapped shut behind them! Smoke curled through the cold corridor as footsteps rushed closer in the darkness.",
                "Batman moved like a shadow, disarming the hidden trigger before the syndicate operatives could strike, exposing the conspiracy to Gotham's dawn."
            ]),
        None, None).await?;

    // 6. Seed Likes & Reading Progress for Test Users
    println!("❤️  Seeding Likes & Reading History for Test Readers...");
    let reader1_id = Uuid::parse_str("10000000-0000-0000-0000-000000000004")?;
    let reader2_id = Uuid::parse_str("10000000-0000-0000-0000-000000000005")?;
    let neb_reader = Uuid::parse_str("40000000-0000-0000-0000-000000000001")?;
    let caf_reader = Uuid::parse_str("40000000-0000-0000-0000-000000000002")?;

    // Likes for reader1 (Adult)
    for wid in &[w1_id, w2_id, w3_id, w6_id, w8_id] {
        sqlx::query(
            "INSERT INTO work_likes (user_id, work_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(reader1_id)
        .bind(wid)
        .execute(&pool)
        .await?;
    }
    // Likes for reader2 (Teen)
    for wid in &[w1_id, w3_id, w6_id, w9_id, w10_id] {
        sqlx::query(
            "INSERT INTO work_likes (user_id, work_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(reader2_id)
        .bind(wid)
        .execute(&pool)
        .await?;
    }
    // Likes for nebula_drifter
    for wid in &[
        w1_id, w2_id, w3_id, w4_id, w5_id, w6_id, w7_id, w8_id, w9_id, w10_id,
    ] {
        sqlx::query(
            "INSERT INTO work_likes (user_id, work_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(neb_reader)
        .bind(wid)
        .execute(&pool)
        .await?;
    }
    // Likes for caffeine_and_fics
    for wid in &[w2_id, w3_id, w6_id, w8_id] {
        sqlx::query(
            "INSERT INTO work_likes (user_id, work_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(caf_reader)
        .bind(wid)
        .execute(&pool)
        .await?;
    }

    // Reading Progress for reader1
    sqlx::query(
        "INSERT INTO user_work_progress (user_id, work_id, last_read_chapter_id, last_read_chapter_sequence, chapter_progress_percent, work_progress_percent, reading_state, last_read_at)
         VALUES ($1, $2, $3, 2, 75.0, 50.0, \x27reading\x27::user_reading_state, NOW() - INTERVAL \x272 hours\x27)
         ON CONFLICT (user_id, work_id) DO NOTHING"
    ).bind(reader1_id).bind(w1_id).bind(ch1_2_id).execute(&pool).await?;

    sqlx::query(
        "INSERT INTO user_work_progress (user_id, work_id, last_read_chapter_id, last_read_chapter_sequence, chapter_progress_percent, work_progress_percent, reading_state, last_read_at)
         VALUES ($1, $2, $3, 1, 40.0, 20.0, \x27reading\x27::user_reading_state, NOW() - INTERVAL \x271 day\x27)
         ON CONFLICT (user_id, work_id) DO NOTHING"
    ).bind(reader1_id).bind(w2_id).bind(ch2_1_id).execute(&pool).await?;

    sqlx::query(
        "INSERT INTO user_work_progress (user_id, work_id, last_read_chapter_id, last_read_chapter_sequence, chapter_progress_percent, work_progress_percent, reading_state, last_read_at)
         VALUES ($1, $2, $3, 2, 100.0, 100.0, \x27completed\x27::user_reading_state, NOW() - INTERVAL \x273 days\x27)
         ON CONFLICT (user_id, work_id) DO NOTHING"
    ).bind(reader1_id).bind(w3_id).bind(ch3_2_id).execute(&pool).await?;

    sqlx::query(
        "INSERT INTO user_work_progress (user_id, work_id, last_read_chapter_id, last_read_chapter_sequence, chapter_progress_percent, work_progress_percent, reading_state, last_read_at)
         VALUES ($1, $2, $3, 2, 90.0, 90.0, \x27reading\x27::user_reading_state, NOW() - INTERVAL \x274 hours\x27)
         ON CONFLICT (user_id, work_id) DO NOTHING"
    ).bind(reader1_id).bind(w8_id).bind(ch8_2_id).execute(&pool).await?;

    // Stale paused reading (21 days ago) for reader1 so "Pick Up Where You Left Off" showcases cleanly
    sqlx::query(
        "INSERT INTO user_work_progress (user_id, work_id, last_read_chapter_id, last_read_chapter_sequence, chapter_progress_percent, work_progress_percent, reading_state, last_read_at)
         VALUES ($1, $2, $3, 1, 45.0, 45.0, \x27reading\x27::user_reading_state, NOW() - INTERVAL \x2721 days\x27)
         ON CONFLICT (user_id, work_id) DO NOTHING"
    ).bind(reader1_id).bind(w10_id).bind(ch10_1_id).execute(&pool).await?;

    // Additional completed/liked reading pairs across test readers so Shadow PMI has real edges
    sqlx::query(
        "INSERT INTO work_likes (user_id, work_id) VALUES ($1, $2), ($1, $3), ($4, $2), ($4, $3), ($5, $2), ($5, $3) ON CONFLICT DO NOTHING"
    )
    .bind(reader1_id)
    .bind(w7_id)
    .bind(w12_id)
    .bind(neb_reader)
    .bind(caf_reader)
    .execute(&pool)
    .await?;

    sqlx::query(
        "INSERT INTO work_likes (user_id, work_id) VALUES ($1, $2), ($3, $2), ($4, $2) ON CONFLICT DO NOTHING"
    )
    .bind(reader1_id)
    .bind(w11_id)
    .bind(reader2_id)
    .bind(neb_reader)
    .execute(&pool)
    .await?;

    // Reading Progress for reader2 (Under 18)
    sqlx::query(
        "INSERT INTO user_work_progress (user_id, work_id, last_read_chapter_id, last_read_chapter_sequence, chapter_progress_percent, work_progress_percent, reading_state, last_read_at)
         VALUES ($1, $2, $3, 1, 60.0, 30.0, \x27reading\x27::user_reading_state, NOW() - INTERVAL \x271 hour\x27)
         ON CONFLICT (user_id, work_id) DO NOTHING"
    ).bind(reader2_id).bind(w1_id).bind(ch1_1_id).execute(&pool).await?;

    sqlx::query(
        "INSERT INTO user_work_progress (user_id, work_id, last_read_chapter_id, last_read_chapter_sequence, chapter_progress_percent, work_progress_percent, reading_state, last_read_at)
         VALUES ($1, $2, $3, 2, 100.0, 100.0, \x27completed\x27::user_reading_state, NOW() - INTERVAL \x272 days\x27)
         ON CONFLICT (user_id, work_id) DO NOTHING"
    ).bind(reader2_id).bind(w6_id).bind(ch6_2_id).execute(&pool).await?;

    // 7. Calculate Dynamic Bayesian Constants & Align All Seeded Works
    println!("📊 Calculating initial Bayesian constants from seeded works...");
    let (global_ratio, confidence_c): (f64, f64) = sqlx::query_as(
        r#"
        SELECT 
            COALESCE(SUM(likes_count)::FLOAT8 / NULLIF(SUM(views_count)::FLOAT8, 0), 0.0) AS global_ratio,
            GREATEST(
                COALESCE(PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY views_count::FLOAT8), 50.0),
                50.0
            ) AS confidence_c
        FROM works
        WHERE status = 'published' AND views_count > 0
        "#,
    )
    .fetch_one(&pool)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO site_scoring_constants (id, confidence_c, global_ratio_r, updated_at)
        VALUES (1, $1, $2, NOW())
        ON CONFLICT (id) DO UPDATE
        SET confidence_c = EXCLUDED.confidence_c,
            global_ratio_r = EXCLUDED.global_ratio_r,
            updated_at = NOW()
        "#,
    )
    .bind(confidence_c)
    .bind(global_ratio)
    .execute(&pool)
    .await?;

    let aligned_count = sqlx::query(
        r#"
        UPDATE works
        SET bayesian_score = (
            (likes_count::FLOAT8 + ($1::FLOAT8 * $2::FLOAT8)) /
            (views_count::FLOAT8 + $1::FLOAT8)
        )
        WHERE status = 'published'
        "#,
    )
    .bind(confidence_c)
    .bind(global_ratio)
    .execute(&pool)
    .await?
    .rows_affected();

    println!(
        "   Derived Global Ratio R: {:.4}, Confidence Constant C: {:.1} (Aligned {} works)",
        global_ratio, confidence_c, aligned_count
    );

    // 8. Seed Work Taste Profiles (Author Moods, Pure-Rust Stylometry, Optional Local Embeddings) & Anonymous Vibe Tallies
    println!("🎭 Seeding Taste Profiles, Stylometry & Anonymous Vibe Tallies...");
    let taste_specs: Vec<(Uuid, &[&str], &str, &str)> = vec![
        (
            w1_id,
            &["reflective", "adventurous", "cozy"],
            "medium",
            "character",
        ),
        (w2_id, &["tense", "mysterious", "dark"], "medium", "plot"),
        (
            w3_id,
            &["mysterious", "adventurous", "cozy"],
            "medium",
            "plot",
        ),
        (w4_id, &["mysterious", "reflective"], "slow", "character"),
        (w5_id, &["adventurous", "action", "tense"], "fast", "plot"),
        (
            w6_id,
            &["reflective", "emotional", "adventurous"],
            "slow",
            "character",
        ),
        (w7_id, &["dark", "tense", "mysterious"], "slow", "character"),
        (
            w8_id,
            &["romantic", "emotional", "action"],
            "medium",
            "character",
        ),
        (
            w9_id,
            &["adventurous", "reflective", "emotional"],
            "medium",
            "balanced",
        ),
        (
            w10_id,
            &["reflective", "adventurous", "mysterious"],
            "medium",
            "balanced",
        ),
        (
            w11_id,
            &["cozy", "adventurous", "mysterious"],
            "medium",
            "balanced",
        ),
        (
            w12_id,
            &["dark", "tense", "mysterious"],
            "slow",
            "character",
        ),
    ];

    for (wid, moods, pacing, focus) in taste_specs {
        let ch_paths: Vec<String> = sqlx::query_scalar(
            "SELECT s3_blob_path FROM chapters WHERE work_id = $1 AND published_at IS NOT NULL ORDER BY sequence_number ASC",
        )
        .bind(wid)
        .fetch_all(&pool)
        .await?;

        let mut htmls = Vec::new();
        for p in &ch_paths {
            if let Ok(h) = storage.fetch_chapter_html(p).await {
                htmls.push(h);
            }
        }
        let prof = shared::stylometry::analyze_prose(&htmls);
        let mood_vec: Vec<String> = moods.iter().map(|s| (*s).to_string()).collect();

        sqlx::query(
            r#"
            INSERT INTO work_taste_profiles (
                work_id, dialogue_ratio, avg_sentence_length, lexical_diversity,
                pov_style, pacing_index, emotional_valence, tension_score,
                analyzed_word_count, author_moods, author_pacing, author_focus, updated_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, NOW())
            ON CONFLICT (work_id) DO UPDATE SET
                dialogue_ratio = EXCLUDED.dialogue_ratio,
                avg_sentence_length = EXCLUDED.avg_sentence_length,
                lexical_diversity = EXCLUDED.lexical_diversity,
                pov_style = EXCLUDED.pov_style,
                pacing_index = EXCLUDED.pacing_index,
                emotional_valence = EXCLUDED.emotional_valence,
                tension_score = EXCLUDED.tension_score,
                analyzed_word_count = EXCLUDED.analyzed_word_count,
                author_moods = EXCLUDED.author_moods,
                author_pacing = EXCLUDED.author_pacing,
                author_focus = EXCLUDED.author_focus,
                updated_at = NOW()
            "#,
        )
        .bind(wid)
        .bind(prof.dialogue_ratio)
        .bind(prof.avg_sentence_length)
        .bind(prof.lexical_diversity)
        .bind(&prof.pov_style)
        .bind(prof.pacing_index)
        .bind(prof.emotional_valence)
        .bind(prof.tension_score)
        .bind(prof.analyzed_word_count)
        .bind(&mood_vec)
        .bind(pacing)
        .bind(focus)
        .execute(&pool)
        .await?;

        // Seed initial aggregated anonymous tallies (no user_id stored!)
        for (idx, m) in mood_vec.iter().enumerate() {
            let count = (6 - idx as i32 * 2).max(2);
            sqlx::query(
                r#"
                INSERT INTO work_vibe_tallies (work_id, dimension, vibe_key, vote_count)
                VALUES ($1, 'mood', $2, $3)
                ON CONFLICT (work_id, dimension, vibe_key) DO UPDATE SET vote_count = EXCLUDED.vote_count
                "#,
            )
            .bind(wid)
            .bind(m)
            .bind(count)
            .execute(&pool)
            .await?;
        }
    }

    // Best-effort enqueue background taste/embedding + shadow PMI jobs if Redis is reachable
    if let Ok(redis_pool) = deadpool_redis::Config::from_url(&config.redis_url)
        .create_pool(Some(deadpool_redis::Runtime::Tokio1))
    {
        let dispatcher = shared::JobDispatcher::new(redis_pool);
        for wid in [
            w1_id, w2_id, w3_id, w4_id, w5_id, w6_id, w7_id, w8_id, w9_id, w10_id, w11_id, w12_id,
        ] {
            let _ = dispatcher
                .dispatch(shared::BackgroundJob::AnalyzeWorkTaste { work_id: wid })
                .await;
        }
        let _ = dispatcher
            .dispatch(shared::BackgroundJob::ComputeRecommendationPmi)
            .await;
    }

    println!("✅ FF2K Comprehensive Seeder Completed Successfully!");
    println!("\n🔑 Quick QA Accounts (All passwords: Password123!):");
    println!("  - Admin:      admin1 (admin1@example.com) [18+ Verified]");
    println!("  - Moderator:  mod1   (mod1@example.com)   [18+ Verified]");
    println!("  - Author:     author1(author1@example.com)[18+ Verified]");
    println!("  - Reader 18+: reader1(reader1@example.com)[18+ Verified - Adult access]");
    println!("  - Reader <18: reader2(reader2@example.com)[Under 18 - General only]");
    println!("\n📚 10 Rich long-form works seeded across all major fandoms & ratings.");

    Ok(())
}

fn generate_chapter_html(opening: &str, paragraphs: &[&str]) -> String {
    let mut html = String::with_capacity(3000);
    html.push_str("<p>");
    html.push_str(opening);
    html.push_str("</p>\n");

    for p in paragraphs {
        html.push_str("<p>");
        html.push_str(p);
        html.push_str("</p>\n");
    }

    // Add lorem prose extension for rich reading length and WPM estimates
    html.push_str("<p>The silence that followed was rich with meaning, the kind of quiet that only comes when long-guarded truths are finally spoken into the open air. Shadows stretched across the polished stone floor as the distant hum of the world beyond continued uninterrupted, unaware of the quiet revolution taking place within these walls.</p>\n");
    html.push_str("<p>To understand the path forward, one had to look closely at the choices that brought them here. Every trial, every sacrifice, every narrow escape in the dark had been a stepping stone toward this singular moment of clarity. In the grand tapestry of fate, no thread was woven by accident.</p>\n");
    html.push_str("<p>As the final light faded from the sky, a quiet resolve settled over the room. Tomorrow would bring new battles, new horizons, and questions that had yet to be answered. But for tonight, there was peace, fellowship, and the steady assurance that they would face whatever came next together.</p>\n");

    html
}

#[allow(clippy::too_many_arguments)]
async fn seed_work(
    pool: &PgPool,
    id: Uuid,
    title: &str,
    slug: &str,
    summary: &str,
    authors_note: Option<&str>,
    rating: ContentRating,
    word_count: i32,
    chapter_count: i32,
    likes_count: i32,
    completion_status: CompletionStatus,
) -> Result<(), Box<dyn std::error::Error>> {
    let views_count = (likes_count * 12).max(100);
    let c = 50.0;
    let r = 0.08;
    let bayesian_score = (likes_count as f64 + (c * r)) / (views_count as f64 + c);

    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, views_count, bayesian_score, status, completion_status)
         VALUES ($1, $2, $3, $4, $5, $6, 'en', $7, $8, $9, $10, $11, 'published'::work_status, $12)
         ON CONFLICT (id) DO UPDATE SET slug = EXCLUDED.slug, likes_count = EXCLUDED.likes_count, views_count = EXCLUDED.views_count, bayesian_score = EXCLUDED.bayesian_score, word_count = EXCLUDED.word_count, chapter_count = EXCLUDED.chapter_count, completion_status = EXCLUDED.completion_status"
    )
    .bind(id)
    .bind(title)
    .bind(slug)
    .bind(summary)
    .bind(authors_note)
    .bind(rating)
    .bind(word_count)
    .bind(chapter_count)
    .bind(likes_count)
    .bind(views_count)
    .bind(bayesian_score)
    .bind(completion_status)
    .execute(pool).await?;
    Ok(())
}

async fn link_author(
    pool: &PgPool,
    wid: Uuid,
    uid: Uuid,
    is_owner: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    sqlx::query("INSERT INTO work_authors (work_id, user_id, is_owner, status) VALUES ($1, $2, $3, \x27accepted\x27::collaboration_status) ON CONFLICT DO NOTHING")
        .bind(wid).bind(uid).bind(is_owner).execute(pool).await?;
    Ok(())
}

async fn link_fandom(
    pool: &PgPool,
    wid: Uuid,
    fid: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    sqlx::query(
        "INSERT INTO work_fandoms (work_id, fandom_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(wid)
    .bind(fid)
    .execute(pool)
    .await?;
    Ok(())
}

async fn link_series(
    pool: &PgPool,
    sid: Uuid,
    wid: Uuid,
    seq: i32,
) -> Result<(), Box<dyn std::error::Error>> {
    sqlx::query("INSERT INTO series_works (series_id, work_id, sequence_number) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(sid).bind(wid).bind(seq).execute(pool).await?;
    Ok(())
}

async fn link_global_tags(
    pool: &PgPool,
    wid: Uuid,
    slugs: &[&str],
) -> Result<(), Box<dyn std::error::Error>> {
    for slug in slugs {
        sqlx::query("INSERT INTO work_global_tags (work_id, tag_id) SELECT $1, id FROM global_tags WHERE slug = $2 ON CONFLICT DO NOTHING")
            .bind(wid).bind(slug).execute(pool).await?;
    }
    Ok(())
}

async fn link_scoped_tags(
    pool: &PgPool,
    wid: Uuid,
    tag_ids: &[&str],
) -> Result<(), Box<dyn std::error::Error>> {
    for tid in tag_ids {
        sqlx::query(
            "INSERT INTO work_scoped_tags (work_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(wid)
        .bind(Uuid::parse_str(tid)?)
        .execute(pool)
        .await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn upload_chapter(
    pool: &PgPool,
    storage: &BlobStorageClient,
    wid: Uuid,
    cid: Uuid,
    seq: i32,
    title: &str,
    word_count: i32,
    content_html: &str,
    note_before: Option<&str>,
    note_after: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let s3_path = format!("chapters/{}/{}.html", wid, cid);

    storage
        .upload_chapter_html(wid, cid, content_html.to_string())
        .await?;

    sqlx::query(
        "INSERT INTO chapters (id, work_id, sequence_number, title, s3_blob_path, word_count, authors_note_before, authors_note_after, published_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NOW())"
    )
    .bind(cid).bind(wid).bind(seq).bind(title).bind(&s3_path).bind(word_count).bind(note_before).bind(note_after)
    .execute(pool).await?;

    Ok(())
}
