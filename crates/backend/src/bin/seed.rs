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
    println!("🌱 Starting FF2K Comprehensive Seeder...");

    let config = AppConfig::load_from_env()?;
    let ctx = DatabaseContext::new(&config).await?;
    let pool = ctx.db;
    let storage = BlobStorageClient::new(&config).await;

    // Ensure completion_status enum and column exist
    let _ = sqlx::query(
        "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'completion_status') THEN CREATE TYPE completion_status AS ENUM ('in_progress', 'complete', 'abandoned'); END IF; END $$;"
    ).execute(&pool).await;
    let _ = sqlx::query(
        "ALTER TABLE works ADD COLUMN IF NOT EXISTS completion_status completion_status NOT NULL DEFAULT 'in_progress'"
    ).execute(&pool).await;

    // 1. Clean previous data
    println!("🧹 Cleaning old test data...");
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
    sqlx::query("DELETE FROM users WHERE id != '00000000-0000-0000-0000-000000000000'")
        .execute(&pool)
        .await?;

    let default_pwd_hash = shared::crypto::hash_password("Password123!").unwrap();

    // 2. Insert Users
    println!("👥 Seeding Users & Authors (All passwords: Password123!)...");
    let users = vec![
        ("11111111-aaaa-1111-aaaa-111111111111", "luke_skywalker", "luke@rebellion.org", UserRole::Author, "1990-05-25", true, false, "US", "Jedi Knight exploring ancient archives, rebuilding the Jedi Order with compassion.", true),
        ("22222222-aaaa-2222-aaaa-222222222222", "padme_amidala", "padme@naboo.gov", UserRole::Author, "1988-08-13", true, true, "DE", "Senator of Naboo. Fierce advocate of galactic democracy, diplomacy, and justice.", true),
        ("33333333-aaaa-3333-aaaa-333333333333", "anakin_skywalker", "anakin@jediorder.org", UserRole::Author, "1988-04-19", true, false, "US", "Hero with No Fear. Best starpilot in the galaxy and Jedi General.", false),
        ("44444444-aaaa-4444-aaaa-444444444444", "hermione_granger", "hermione@hogwarts.edu", UserRole::Author, "1992-09-19", true, false, "GB", "Arithmancy enthusiast, Hogwarts historian, and champion for magical creature rights.", true),
        ("55555555-aaaa-5555-aaaa-555555555555", "harry_potter", "harry@aurors.gov.uk", UserRole::Author, "1992-07-31", true, false, "GB", "Auror, Gryffindor Seeker, and defender of the magical community.", true),
        ("66666666-aaaa-6666-aaaa-666666666666", "tony_stark", "tony@starkindustries.com", UserRole::Author, "1970-05-29", true, true, "US", "Genius, billionaire, playboy, philanthropist. Building a suit of armor around the world.", true),
        ("77777777-aaaa-7777-aaaa-777777777777", "peter_parker", "peter@dailybugle.net", UserRole::Author, "2001-08-10", true, false, "US", "Your friendly neighborhood Spider-Man. Science lover and freelance photographer.", true),
        ("88888888-aaaa-8888-aaaa-888888888888", "frodo_baggins", "frodo@shire.me", UserRole::Author, "1990-09-22", true, false, "NZ", "Ring-bearer of Bag End. Chronicler of the Red Book of Westmarch.", true),
        ("99999999-aaaa-9999-aaaa-999999999999", "bruce_wayne", "bruce@wayneenterprises.com", UserRole::Reader, "1985-02-19", true, true, "US", "Gotham philanthropist and nocturnal reader of investigative fiction.", true),
        ("aaaaaaaa-bbbb-aaaa-bbbb-aaaaaaaaaaaa", "talia_al_ghul", "talia@shadows.org", UserRole::Reader, "1989-11-03", true, false, "FR", "Reader of ancient chronicles, dynasties, and strategic warfare.", false),
        ("bbbbbbbb-cccc-bbbb-cccc-bbbbbbbbbbbb", "test", "test@example.com", UserRole::Author, "1995-01-01", true, true, "US", "Platform testing account with full creator access.", true),
    ];

    for (uid, uname, email, role, dob, age_v, adult_v, country, bio, public_l) in users {
        let user_id = Uuid::parse_str(uid)?;
        let date = chrono::NaiveDate::parse_from_str(dob, "%Y-%m-%d")?;

        sqlx::query(
            "INSERT INTO users (id, username, email, role, date_of_birth, is_age_verified, adult_content_enabled, country_code, status, bio, likes_list_public)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'active'::user_status, $9, $10)
             ON CONFLICT (id) DO NOTHING"
        )
        .bind(user_id)
        .bind(uname)
        .bind(email)
        .bind(role)
        .bind(date)
        .bind(age_v)
        .bind(adult_v)
        .bind(country)
        .bind(bio)
        .bind(public_l)
        .execute(&pool)
        .await?;

        sqlx::query(
            "INSERT INTO user_identities (user_id, provider, provider_sub_id, password_hash)
             VALUES ($1, 'email', $2, $3)
             ON CONFLICT (provider, provider_sub_id) DO UPDATE SET password_hash = EXCLUDED.password_hash"
        )
        .bind(user_id)
        .bind(email)
        .bind(&default_pwd_hash)
        .execute(&pool)
        .await?;
    }

    // 3. Characters & Relationships
    println!("🏷️ Seeding Characters and M:N Relationships...");
    let sw_id = Uuid::parse_str("11111111-1111-1111-1111-111111111111")?;
    let hp_id = Uuid::parse_str("22222222-2222-2222-2222-222222222222")?;
    let lotr_id = Uuid::parse_str("33333333-3333-3333-3333-333333333333")?;
    let mcu_id = Uuid::parse_str("44444444-4444-4444-4444-444444444444")?;

    seed_scoped_tags(&pool, sw_id, hp_id, lotr_id, mcu_id).await?;

    // 4. Series
    println!("📚 Seeding Series...");
    let s1 = Uuid::parse_str("e0000001-1111-1111-1111-111111111111")?;
    let s2 = Uuid::parse_str("e0000002-2222-2222-2222-222222222222")?;

    sqlx::query("INSERT INTO series (id, title, summary, is_multi_author) VALUES ($1, $2, $3, false) ON CONFLICT DO NOTHING")
        .bind(s1).bind("The Hogwarts Grimoires").bind("A deep dive into forgotten magic, ancient wards, and the mysteries of Hogwarts.").execute(&pool).await?;
    sqlx::query("INSERT INTO series_authors (series_id, user_id, role, position, status) VALUES ($1, $2, 'owner', 0, 'accepted') ON CONFLICT DO NOTHING")
        .bind(s1).bind(Uuid::parse_str("44444444-aaaa-4444-aaaa-444444444444")?).execute(&pool).await?;

    sqlx::query("INSERT INTO series (id, title, summary, is_multi_author) VALUES ($1, $2, $3, false) ON CONFLICT DO NOTHING")
        .bind(s2).bind("Tales of the Undying Lands").bind("Chronicles of Middle-earth beyond the sea, where old memories find quiet rest.").execute(&pool).await?;
    sqlx::query("INSERT INTO series_authors (series_id, user_id, role, position, status) VALUES ($1, $2, 'owner', 0, 'accepted') ON CONFLICT DO NOTHING")
        .bind(s2).bind(Uuid::parse_str("88888888-aaaa-8888-aaaa-888888888888")?).execute(&pool).await?;

    // 5. Works & Chapters
    println!("📖 Seeding Stories & Uploading Chapters to MinIO/S3...");
    seed_work_1(&pool, &storage, sw_id).await?;
    seed_work_2(&pool, &storage, sw_id).await?;
    seed_work_3(&pool, &storage, hp_id, s1).await?;
    seed_work_4(&pool, &storage, hp_id, s1).await?;
    seed_work_5(&pool, &storage, mcu_id).await?;
    seed_work_6(&pool, &storage, lotr_id, s2).await?;
    seed_work_7(&pool, &storage, sw_id).await?;

    // 6. Likes distribution
    println!("❤️ Distributing Story Likes...");
    distribute_likes(&pool).await?;

    println!("✅ Seeding Complete! Enjoy your rich FF2K environment!");
    Ok(())
}
async fn seed_scoped_tags(
    pool: &PgPool,
    sw_id: Uuid,
    hp_id: Uuid,
    lotr_id: Uuid,
    mcu_id: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    let chars = vec![
        (
            "c0000001-1111-1111-1111-111111111111",
            sw_id,
            "Luke Skywalker",
            "luke-skywalker",
        ),
        (
            "c0000002-1111-1111-1111-111111111111",
            sw_id,
            "Anakin Skywalker",
            "anakin-skywalker",
        ),
        (
            "c0000003-1111-1111-1111-111111111111",
            sw_id,
            "Padmé Amidala",
            "padme-amidala",
        ),
        (
            "c0000004-1111-1111-1111-111111111111",
            sw_id,
            "Leia Organa",
            "leia-organa",
        ),
        (
            "c0000005-1111-1111-1111-111111111111",
            sw_id,
            "Han Solo",
            "han-solo",
        ),
        (
            "c0000006-1111-1111-1111-111111111111",
            sw_id,
            "Ahsoka Tano",
            "ahsoka-tano",
        ),
        (
            "c0000007-2222-2222-2222-222222222222",
            hp_id,
            "Harry Potter",
            "harry-potter",
        ),
        (
            "c0000008-2222-2222-2222-222222222222",
            hp_id,
            "Hermione Granger",
            "hermione-granger",
        ),
        (
            "c0000009-2222-2222-2222-222222222222",
            hp_id,
            "Ron Weasley",
            "ron-weasley",
        ),
        (
            "c0000010-4444-4444-4444-444444444444",
            mcu_id,
            "Tony Stark",
            "tony-stark",
        ),
        (
            "c0000011-4444-4444-4444-444444444444",
            mcu_id,
            "Peter Parker",
            "peter-parker",
        ),
        (
            "c0000012-4444-4444-4444-444444444444",
            mcu_id,
            "Steve Rogers",
            "steve-rogers",
        ),
        (
            "c0000013-3333-3333-3333-333333333333",
            lotr_id,
            "Frodo Baggins",
            "frodo-baggins",
        ),
        (
            "c0000014-3333-3333-3333-333333333333",
            lotr_id,
            "Samwise Gamgee",
            "samwise-gamgee",
        ),
    ];

    for (cid, fid, cname, cslug) in chars {
        sqlx::query(
            "INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical)
             VALUES ($1, $2, 'character'::scoped_tag_type, $3, $4, true)
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(Uuid::parse_str(cid)?)
        .bind(fid)
        .bind(cname)
        .bind(cslug)
        .execute(pool)
        .await?;
    }

    let rels = vec![
        (
            "d0000001-1111-1111-1111-111111111111",
            sw_id,
            "Anakin Skywalker / Padmé Amidala",
            "anakin-skywalker-padme-amidala",
            "c0000002-1111-1111-1111-111111111111",
            "c0000003-1111-1111-1111-111111111111",
        ),
        (
            "d0000002-1111-1111-1111-111111111111",
            sw_id,
            "Han Solo / Leia Organa",
            "han-solo-leia-organa",
            "c0000005-1111-1111-1111-111111111111",
            "c0000004-1111-1111-1111-111111111111",
        ),
        (
            "d0000003-2222-2222-2222-222222222222",
            hp_id,
            "Ron Weasley / Hermione Granger",
            "ron-weasley-hermione-granger",
            "c0000009-2222-2222-2222-222222222222",
            "c0000008-2222-2222-2222-222222222222",
        ),
    ];

    for (rid, fid, rname, rslug, char1, char2) in rels {
        let rel_uuid = Uuid::parse_str(rid)?;
        let c1_uuid = Uuid::parse_str(char1)?;
        let c2_uuid = Uuid::parse_str(char2)?;

        sqlx::query(
            "INSERT INTO scoped_tags (id, fandom_id, tag_type, canonical_name, slug, is_canonical)
             VALUES ($1, $2, 'relation'::scoped_tag_type, $3, $4, true)
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(rel_uuid)
        .bind(fid)
        .bind(rname)
        .bind(rslug)
        .execute(pool)
        .await?;

        sqlx::query("INSERT INTO relationship_characters (relationship_id, character_id, position) VALUES ($1, $2, 0) ON CONFLICT DO NOTHING")
            .bind(rel_uuid).bind(c1_uuid).execute(pool).await?;
        sqlx::query("INSERT INTO relationship_characters (relationship_id, character_id, position) VALUES ($1, $2, 1) ON CONFLICT DO NOTHING")
            .bind(rel_uuid).bind(c2_uuid).execute(pool).await?;
    }

    Ok(())
}

async fn distribute_likes(pool: &PgPool) -> Result<(), Box<dyn std::error::Error>> {
    let likes = vec![
        (
            "a0000001-1111-1111-1111-111111111111",
            vec![
                "22222222-aaaa-2222-aaaa-222222222222",
                "44444444-aaaa-4444-aaaa-444444444444",
                "77777777-aaaa-7777-aaaa-777777777777",
                "88888888-aaaa-8888-aaaa-888888888888",
                "99999999-aaaa-9999-aaaa-999999999999",
            ],
        ),
        (
            "a0000002-2222-2222-2222-222222222222",
            vec![
                "11111111-aaaa-1111-aaaa-111111111111",
                "44444444-aaaa-4444-aaaa-444444444444",
                "55555555-aaaa-5555-aaaa-555555555555",
                "66666666-aaaa-6666-aaaa-666666666666",
                "77777777-aaaa-7777-aaaa-777777777777",
                "99999999-aaaa-9999-aaaa-999999999999",
            ],
        ),
        (
            "a0000003-3333-3333-3333-333333333333",
            vec![
                "11111111-aaaa-1111-aaaa-111111111111",
                "22222222-aaaa-2222-aaaa-222222222222",
                "55555555-aaaa-5555-aaaa-555555555555",
                "77777777-aaaa-7777-aaaa-777777777777",
                "88888888-aaaa-8888-aaaa-888888888888",
            ],
        ),
        (
            "a0000005-5555-5555-5555-555555555555",
            vec![
                "11111111-aaaa-1111-aaaa-111111111111",
                "22222222-aaaa-2222-aaaa-222222222222",
                "44444444-aaaa-4444-aaaa-444444444444",
                "55555555-aaaa-5555-aaaa-555555555555",
                "88888888-aaaa-8888-aaaa-888888888888",
                "99999999-aaaa-9999-aaaa-999999999999",
            ],
        ),
        (
            "a0000006-6666-6666-6666-666666666666",
            vec![
                "11111111-aaaa-1111-aaaa-111111111111",
                "44444444-aaaa-4444-aaaa-444444444444",
                "77777777-aaaa-7777-aaaa-777777777777",
            ],
        ),
    ];

    for (wid, uids) in likes {
        let work_id = Uuid::parse_str(wid)?;
        for uid in uids {
            let user_id = Uuid::parse_str(uid)?;
            let _ = sqlx::query(
                "INSERT INTO work_likes (work_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
            )
            .bind(work_id)
            .bind(user_id)
            .execute(pool)
            .await;
        }
    }
    Ok(())
}

async fn seed_work_1(
    pool: &PgPool,
    storage: &BlobStorageClient,
    fid: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    let wid = Uuid::parse_str("a0000001-1111-1111-1111-111111111111")?;
    let author_id = Uuid::parse_str("11111111-aaaa-1111-aaaa-111111111111")?;

    insert_work(pool, wid, "Echoes of the Force", "echoes-of-the-force", 
        "Following the victory at Endor, Luke journeys to the remote world of Ossus searching for remnants of the ancient Jedi temple.",
        Some("Written with love for classic expanded universe lore. Enjoy the journey into the deep mystery of the Force!"),
        ContentRating::General, CompletionStatus::Complete, 3850, 3, 14).await?;

    link_author(pool, wid, author_id, true).await?;
    link_fandom(pool, wid, fid).await?;
    link_global_tags(pool, wid, &["gen", "found-family", "no-warnings-apply"]).await?;
    link_scoped_tags(pool, wid, &["c0000001-1111-1111-1111-111111111111"]).await?;

    upload_chapter(pool, storage, wid, 1, "The Desert Winds of Ossus", 1250,
        "<p>The twin suns had already dipped beneath the jagged canyons of Ossus when the starfighter touched down on the ancient landing plateau.</p><p>Luke Skywalker shut down the primary sublight drives and took a deep breath. Through the cockpit viewport, the vast landscape stretched before him in shades of ochre and violet.</p><blockquote>The past is not truly gone, Luke thought. It whispers in every grain of sand on this world.</blockquote><p>Climbing down from the starfighter with his silver-hilted lightsaber hooked securely at his belt, Luke reached out through the Force. A gentle pulse answered him from the subterranean caverns below.</p>",
        Some("Welcome to Chapter 1! Luke begins his journey into forgotten star systems."),
        Some("Thanks for reading! Chapter 2 follows Luke into the ancient library vault.")).await?;

    upload_chapter(pool, storage, wid, 2, "The Vault of Knowledge", 1400,
        "<p>Stone stairs descended into darkness beneath the ruins of the Great Library. Luke illuminated the passage with the emerald glow of his lightsaber blade.</p><p>Around him, ancient datapad crystals rested undisturbed in stone niches, preserved against the ravages of millennia by the dry planetary atmosphere.</p><p>He ran his gloved hand over a high relief carving depicting the early Masters of Tython gathering in communion around a central tree of light.</p>",
        Some("Inside the sealed stone archives beneath the canyon floor."), None).await?;

    upload_chapter(pool, storage, wid, 3, "A Guiding Light", 1200,
        "<p>At the center of the lowest chamber sat a meditation plinth of obsidian stone. As Luke sat cross-legged upon it, the Force swirled around him like a warm current.</p><p>Images flickered in his mind: young initiates learning forms in sunlit courtyards, starships departing for distant rims, and the enduring promise of the light.</p><p>He smiled softly. The Jedi Order was not merely buildings or ancient scrolls. It was the living current of hope that bound the galaxy together.</p>",
        None, Some("Ossus arc completed. Next journey will lead toward Tython.")).await?;

    Ok(())
}

async fn seed_work_2(
    pool: &PgPool,
    storage: &BlobStorageClient,
    fid: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    let wid = Uuid::parse_str("a0000002-2222-2222-2222-222222222222")?;
    let padme_id = Uuid::parse_str("22222222-aaaa-2222-aaaa-222222222222")?;
    let anakin_id = Uuid::parse_str("33333333-aaaa-3333-aaaa-333333333333")?;

    insert_work(pool, wid, "The Coruscant Conspiracy", "the-coruscant-conspiracy",
        "In the shadow of the Senate rotunda, Senator Amidala uncovers a clandestine plot that reaches deep into the Republic military.",
        Some("Co-authored by Padme and Anakin. Exploring the delicate balance of politics and Jedi duty."),
        ContentRating::Teen, CompletionStatus::InProgress, 4200, 2, 28).await?;

    link_author(pool, wid, padme_id, true).await?;
    link_author(pool, wid, anakin_id, false).await?;
    link_fandom(pool, wid, fid).await?;
    link_global_tags(
        pool,
        wid,
        &["f-m", "angst", "slow-burn", "no-warnings-apply"],
    )
    .await?;
    link_scoped_tags(
        pool,
        wid,
        &[
            "d0000001-1111-1111-1111-111111111111",
            "c0000002-1111-1111-1111-111111111111",
            "c0000003-1111-1111-1111-111111111111",
        ],
    )
    .await?;

    upload_chapter(pool, storage, wid, 1, "Whispers in the Rotunda", 2100,
        "<p>The Grand Convocation Chamber buzzed with the agitated murmurs of two thousand delegacies. Padmé watched the glowing holoscreens with a furrowed brow.</p><p>An encrypted data packet had arrived in her private terminal an hour before session—detailing unexplained supply requisitions diverted toward the Outer Rim.</p><p>'Padmé,' a familiar voice spoke from the shadows of the balcony doorway. Anakin stepped forward, his Jedi cloak draped over his shoulders. 'We need to talk about what you found.'</p>",
        Some("Political intrigue in the heart of Coruscant."), None).await?;

    upload_chapter(pool, storage, wid, 2, "Shadows over Level 1313", 2100,
        "<p>Descending through the smog-choked air traffic lanes into the lower depths of Coruscant, their speeder slipped past industrial ventilation towers.</p><p>Padmé adjusted her hooded mantle while Anakin checked the power cell on his lightsaber. In the underworld below the glittering skyscrapers, truth was a dangerous currency.</p>",
        None, Some("Anakin and Padme must decide who they can truly trust.")).await?;

    Ok(())
}

async fn seed_work_3(
    pool: &PgPool,
    storage: &BlobStorageClient,
    fid: Uuid,
    sid: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    let wid = Uuid::parse_str("a0000003-3333-3333-3333-333333333333")?;
    let hermione_id = Uuid::parse_str("44444444-aaaa-4444-aaaa-444444444444")?;

    insert_work(pool, wid, "The Secret of the Restricted Section", "secret-of-the-restricted-section",
        "During her fifth year, Hermione stumbles upon a sealed chamber hidden behind the Arithmancy section of the Hogwarts library.",
        Some("Part 1 of The Hogwarts Grimoires series."),
        ContentRating::Teen, CompletionStatus::Complete, 2900, 2, 19).await?;

    link_author(pool, wid, hermione_id, true).await?;
    link_fandom(pool, wid, fid).await?;
    link_series(pool, sid, wid, 1).await?;
    link_global_tags(
        pool,
        wid,
        &["gen", "fluff", "found-family", "no-warnings-apply"],
    )
    .await?;
    link_scoped_tags(
        pool,
        wid,
        &[
            "c0000008-2222-2222-2222-222222222222",
            "c0000007-2222-2222-2222-222222222222",
        ],
    )
    .await?;

    upload_chapter(pool, storage, wid, 1, "The Locked Grimoire", 1450,
        "<p>The scent of aged vellum and beeswax always brought Hermione a sense of comforting clarity. It was past curfew, but the special library pass signed by Professor McGonagall gleamed on the desk beside her stack of parchment.</p><p>Behind a row of heavy folio volumes on fourteenth-century charm theory, her fingertips brushed against a slight depression in the stone wall. A soft silver chime echoed through the silent stacks.</p>",
        Some("Hermione discovers an unusual binding with silver runes."), None).await?;

    upload_chapter(pool, storage, wid, 2, "The Language of the Founders", 1450,
        "<p>The hidden alcove held only a single oak lectern upon which rested an unblemished leather volume bound with silver clasps.</p><p>'Incredible,' Hermione whispered under her breath, turning the first leaf with gentle reverence. The illuminated script shifted subtly before her eyes, translating itself into clear Latin and Old English.</p>",
        None, Some("Translating the parchment yields unexpected warnings.")).await?;

    Ok(())
}

async fn seed_work_4(
    pool: &PgPool,
    storage: &BlobStorageClient,
    fid: Uuid,
    sid: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    let wid = Uuid::parse_str("a0000004-4444-4444-4444-444444444444")?;
    let hermione_id = Uuid::parse_str("44444444-aaaa-4444-aaaa-444444444444")?;

    insert_work(pool, wid, "Alchemy and Ancient Runes", "alchemy-and-ancient-runes",
        "Hermione deciphering Nicolas Flamel's early journal entries on alchemical transfiguration.",
        Some("Part 2 of The Hogwarts Grimoires series."),
        ContentRating::Teen, CompletionStatus::InProgress, 1650, 1, 11).await?;

    link_author(pool, wid, hermione_id, true).await?;
    link_fandom(pool, wid, fid).await?;
    link_series(pool, sid, wid, 2).await?;
    link_global_tags(pool, wid, &["gen", "fluff", "no-warnings-apply"]).await?;
    link_scoped_tags(pool, wid, &["c0000008-2222-2222-2222-222222222222"]).await?;

    upload_chapter(pool, storage, wid, 1, "The Alchemical Matrix", 1650,
        "<p>Alchemy was not simply the crude desire to turn lead into gold; it was the discipline of spiritual and structural refinement. Hermione dipped her sugar-quill in black ink and began annotating Flamel's geometric diagrams.</p>",
        Some("Exploring early transfiguration theory."), None).await?;

    Ok(())
}

async fn seed_work_5(
    pool: &PgPool,
    storage: &BlobStorageClient,
    fid: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    let wid = Uuid::parse_str("a0000005-5555-5555-5555-555555555555")?;
    let tony_id = Uuid::parse_str("66666666-aaaa-6666-aaaa-666666666666")?;
    let peter_id = Uuid::parse_str("77777777-aaaa-7777-aaaa-777777777777")?;

    insert_work(pool, wid, "Quantum Resonance", "quantum-resonance",
        "An accidental laboratory paradox shifts Tony and Peter into an adjacent timeline where the Battle of New York had a very different outcome.",
        Some("Co-written by Tony and Peter! Heavy science banter and intense multiverse action."),
        ContentRating::Mature, CompletionStatus::Abandoned, 5600, 3, 34).await?;

    link_author(pool, wid, tony_id, true).await?;
    link_author(pool, wid, peter_id, false).await?;
    link_fandom(pool, wid, fid).await?;
    link_global_tags(
        pool,
        wid,
        &[
            "gen",
            "alternate-universe",
            "hurt-comfort",
            "graphic-violence",
        ],
    )
    .await?;
    link_scoped_tags(
        pool,
        wid,
        &[
            "c0000010-4444-4444-4444-444444444444",
            "c0000011-4444-4444-4444-444444444444",
        ],
    )
    .await?;

    upload_chapter(pool, storage, wid, 1, "A Glitch in the Arc Reactor", 1900,
        "<p>'Mr. Stark, is that reading normal?' Peter leaned over the holographic workbench, pointing at a spiking sinusoidal wave in the tachyon containment chamber.</p><p>Tony didn't look up from his coffee mug. 'Depends on your definition of normal, kid. If your definition includes spontaneous temporal refraction, then yeah, perfectly normal.'</p>",
        Some("When experimental particle physics goes sideways."), None).await?;

    upload_chapter(pool, storage, wid, 2, "Parallel Manhattan", 1850,
        "<p>The skyline was familiar, yet completely wrong. The Chrysler building was still standing, but Stark Tower bore a massive shield crest and armed patrol drones zipped between rooftops.</p>",
        Some("Navigating a skyline that shouldn't exist."), None).await?;

    upload_chapter(pool, storage, wid, 3, "Calibrating the Beacon", 1850,
        "<p>'We only get one shot at synchronizing the phase coils,' Peter shouted over the hum of the improvised quantum tether. Tony smiled through the HUD of his armor. 'Then let's make it count, kid.'</p>",
        None, Some("Tony and Peter build an emergency quantum tether.")).await?;

    Ok(())
}

async fn seed_work_6(
    pool: &PgPool,
    storage: &BlobStorageClient,
    fid: Uuid,
    sid: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    let wid = Uuid::parse_str("a0000006-6666-6666-6666-666666666666")?;
    let frodo_id = Uuid::parse_str("88888888-aaaa-8888-aaaa-888888888888")?;

    insert_work(pool, wid, "The White Ships of the Grey Havens", "the-white-ships-of-the-grey-havens",
        "Reflections from the high bow of the elven ship as the shores of Lindon fade into evening mist.",
        Some("Part of Tales of the Undying Lands."),
        ContentRating::General, CompletionStatus::Complete, 1800, 1, 16).await?;

    link_author(pool, wid, frodo_id, true).await?;
    link_fandom(pool, wid, fid).await?;
    link_series(pool, sid, wid, 1).await?;
    link_global_tags(pool, wid, &["gen", "angst", "no-warnings-apply"]).await?;
    link_scoped_tags(pool, wid, &["c0000013-3333-3333-3333-333333333333"]).await?;

    upload_chapter(pool, storage, wid, 1, "Beyond the Western Sea", 1800,
        "<p>The grey rain-curtain of this world rolled back, and all was turned into silver glass. Then the white shores grew clear, and beyond them a far green country under a swift sunrise.</p>",
        Some("Quiet peace in the West."), None).await?;

    Ok(())
}

async fn seed_work_7(
    pool: &PgPool,
    storage: &BlobStorageClient,
    fid: Uuid,
) -> Result<(), Box<dyn std::error::Error>> {
    let wid = Uuid::parse_str("a0000007-7777-7777-7777-777777777777")?;
    let padme_id = Uuid::parse_str("22222222-aaaa-2222-aaaa-222222222222")?;

    insert_work(
        pool,
        wid,
        "Midnight on Naboo",
        "midnight-on-naboo",
        "A quiet, secluded evening under the moonlight at the Lake Country retreat.",
        Some("Romance and warmth during peaceful days on Naboo."),
        ContentRating::Explicit,
        CompletionStatus::Complete,
        2100,
        1,
        23,
    )
    .await?;

    link_author(pool, wid, padme_id, true).await?;
    link_fandom(pool, wid, fid).await?;
    link_global_tags(pool, wid, &["f-m", "fluff", "no-warnings-apply"]).await?;
    link_scoped_tags(
        pool,
        wid,
        &[
            "d0000001-1111-1111-1111-111111111111",
            "c0000002-1111-1111-1111-111111111111",
            "c0000003-1111-1111-1111-111111111111",
        ],
    )
    .await?;

    upload_chapter(pool, storage, wid, 1, "Moonlight over the Falls", 2100,
        "<p>The night air carried the fragrance of water lilies from the lake below. Balcony curtains billowed gently in the summer breeze as candlelight flickered across the marble floor.</p>",
        Some("Warmth and romance on the veranda."), None).await?;

    Ok(())
}

// Helpers
#[allow(clippy::too_many_arguments)]
async fn insert_work(
    pool: &PgPool,
    id: Uuid,
    title: &str,
    slug: &str,
    summary: &str,
    authors_note: Option<&str>,
    rating: ContentRating,
    completion_status: CompletionStatus,
    word_count: i32,
    chapter_count: i32,
    likes_count: i32,
) -> Result<(), Box<dyn std::error::Error>> {
    sqlx::query(
        "INSERT INTO works (id, title, slug, summary, authors_note, rating, language, word_count, chapter_count, likes_count, status, completion_status)
         VALUES ($1, $2, $3, $4, $5, $6, 'en', $7, $8, $9, 'published'::work_status, $10)
         ON CONFLICT (id) DO UPDATE SET slug = EXCLUDED.slug, likes_count = EXCLUDED.likes_count, word_count = EXCLUDED.word_count, chapter_count = EXCLUDED.chapter_count, completion_status = EXCLUDED.completion_status"
    )
    .bind(id).bind(title).bind(slug).bind(summary).bind(authors_note).bind(rating).bind(word_count).bind(chapter_count).bind(likes_count).bind(completion_status)
    .execute(pool).await?;
    Ok(())
}

async fn link_author(
    pool: &PgPool,
    wid: Uuid,
    uid: Uuid,
    is_owner: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    sqlx::query("INSERT INTO work_authors (work_id, user_id, is_owner, status) VALUES ($1, $2, $3, 'accepted'::collaboration_status) ON CONFLICT DO NOTHING")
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
    seq: i32,
    title: &str,
    word_count: i32,
    content_html: &str,
    note_before: Option<&str>,
    note_after: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let cid = Uuid::new_v4();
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
