use crate::state::AppState;
use chrono::{DateTime, Utc};
use deadpool_redis::redis::AsyncCommands;
use shared::{AppError, AppResult};

const SITEMAP_TTL_SECONDS: u64 = 43200; // 12 hours

fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[derive(sqlx::FromRow)]
struct SitemapWorkRow {
    slug: String,
    completion_status: shared::models::CompletionStatus,
    bayesian_score: f64,
    updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct SitemapFandomRow {
    slug: String,
    created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct SitemapUserRow {
    username: String,
    likes_list_public: bool,
    reading_list_public: bool,
    updated_at: DateTime<Utc>,
}

pub async fn get_robots_txt(base_url: &str) -> AppResult<String> {
    let clean_base = base_url.trim_end_matches('/');
    let body = format!(
        "# Blockierte Bots\n\
        User-agent: GPTBot\n\
        User-agent: ClaudeBot\n\
        User-agent: Claude-Web\n\
        User-agent: anthropic-ai\n\
        User-agent: Google-Extended\n\
        User-agent: Google-CloudVertexBot\n\
        User-agent: GoogleOther\n\
        User-agent: PerplexityBot\n\
        User-agent: Bytespider\n\
        User-agent: Meta-ExternalAgent\n\
        User-agent: FacebookBot\n\
        User-agent: Amazonbot\n\
        User-agent: Applebot-Extended\n\
        User-agent: DeepSeekBot\n\
        User-agent: ChatGLM-Spider\n\
        User-agent: CCBot\n\
        User-agent: cohere-ai\n\
        User-agent: Diffbot\n\
        User-agent: YouBot\n\
        User-agent: PhindBot\n\
        User-agent: Timpibot\n\
        User-agent: omgilibot\n\
        User-agent: img2dataset\n\
        User-agent: Operator\n\
        User-agent: Devin\n\
        User-agent: xAI-Bot\n\
        Disallow: /\n\n\
        User-agent: ia_archiver\n\
        Allow: /\n\n\
        User-agent: *\n\
        Disallow: /auth/\n\
        Disallow: /login\n\
        Disallow: /register\n\
        Disallow: /logout\n\
        Disallow: /author/\n\
        Disallow: /moderator/\n\
        Disallow: /admin/\n\
        Disallow: /profile\n\
        Disallow: /api/\n\
        Disallow: /*?*sort=\n\
        Disallow: /*?*filter=\n\
        Disallow: /*?*search=\n\
        Disallow: /*?*q=\n\
        Disallow: /*?*page=\n\n\
        Sitemap: {}/sitemap.xml\n",
        clean_base
    );
    Ok(body)
}

pub async fn get_sitemap_index(state: &AppState, base_url: &str) -> AppResult<String> {
    let clean_base = base_url.trim_end_matches('/');
    let cache_key = format!("sitemap:index:{}", clean_base);

    if let Ok(mut conn) = state.redis().get().await {
        if let Ok(Some(cached)) = conn.get::<_, Option<String>>(&cache_key).await {
            return Ok(cached);
        }
    }

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <sitemapindex xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );

    let sitemaps = [
        format!("{}/sitemap-pages.xml", clean_base),
        format!("{}/sitemap-works.xml", clean_base),
        format!("{}/sitemap-fandoms.xml", clean_base),
        format!("{}/sitemap-users.xml", clean_base),
    ];

    for sitemap_loc in sitemaps {
        xml.push_str("    <sitemap>\n");
        xml.push_str(&format!(
            "        <loc>{}</loc>\n",
            escape_xml(&sitemap_loc)
        ));
        xml.push_str("    </sitemap>\n");
    }

    xml.push_str("</sitemapindex>\n");

    if let Ok(mut conn) = state.redis().get().await {
        let _: Result<(), _> = conn.set_ex(&cache_key, &xml, SITEMAP_TTL_SECONDS).await;
    }

    Ok(xml)
}

pub async fn get_pages_sitemap(state: &AppState, base_url: &str) -> AppResult<String> {
    let clean_base = base_url.trim_end_matches('/');
    let cache_key = format!("sitemap:pages:{}", clean_base);

    if let Ok(mut conn) = state.redis().get().await {
        if let Ok(Some(cached)) = conn.get::<_, Option<String>>(&cache_key).await {
            return Ok(cached);
        }
    }

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );

    let pages: [(&str, &str, &str); 5] = [
        ("", "daily", "1.0"),
        ("/search", "daily", "0.9"),
        ("/fandoms", "daily", "0.8"),
        ("/legal/privacy", "monthly", "0.3"),
        ("/legal/tos", "monthly", "0.3"),
    ];

    for (path, changefreq, priority) in pages {
        let loc = format!("{}{}", clean_base, path);
        xml.push_str("    <url>\n");
        xml.push_str(&format!("        <loc>{}</loc>\n", escape_xml(&loc)));
        xml.push_str(&format!(
            "        <changefreq>{}</changefreq>\n",
            changefreq
        ));
        xml.push_str(&format!("        <priority>{}</priority>\n", priority));
        xml.push_str("    </url>\n");
    }

    xml.push_str("</urlset>\n");

    if let Ok(mut conn) = state.redis().get().await {
        let _: Result<(), _> = conn.set_ex(&cache_key, &xml, SITEMAP_TTL_SECONDS).await;
    }

    Ok(xml)
}

pub fn calculate_work_changefreq_and_priority(
    completion_status: shared::models::CompletionStatus,
    bayesian_score: f64,
    updated_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> (&'static str, String) {
    let age_days = (now - updated_at).num_days();

    let changefreq = match completion_status {
        shared::models::CompletionStatus::Complete
        | shared::models::CompletionStatus::Abandoned => "yearly",
        shared::models::CompletionStatus::InProgress => {
            if age_days < 7 {
                "daily"
            } else if age_days < 30 {
                "weekly"
            } else if age_days < 180 {
                "monthly"
            } else {
                "yearly"
            }
        }
    };

    let mut priority: f64 = 0.3;
    if completion_status == shared::models::CompletionStatus::Complete {
        priority += 0.1;
    }
    if age_days < 30 {
        priority += 0.1;
    }
    priority += bayesian_score.clamp(0.0, 1.0) * 0.5;

    let priority = priority.clamp(0.1, 1.0);
    let priority_str = format!("{:.1}", priority);

    (changefreq, priority_str)
}

pub async fn get_works_sitemap(state: &AppState, base_url: &str) -> AppResult<String> {
    let clean_base = base_url.trim_end_matches('/');
    let cache_key = format!("sitemap:works:{}", clean_base);

    if let Ok(mut conn) = state.redis().get().await {
        if let Ok(Some(cached)) = conn.get::<_, Option<String>>(&cache_key).await {
            return Ok(cached);
        }
    }

    let rows = sqlx::query_as::<_, SitemapWorkRow>(
        "SELECT slug, completion_status, bayesian_score, updated_at FROM works WHERE status = 'published' ORDER BY updated_at DESC LIMIT 50000",
    )
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );

    let now = Utc::now();
    for row in rows {
        let loc = format!("{}/works/{}", clean_base, row.slug);
        let lastmod = row.updated_at.format("%Y-%m-%d").to_string();
        let (changefreq, priority) = calculate_work_changefreq_and_priority(
            row.completion_status,
            row.bayesian_score,
            row.updated_at,
            now,
        );
        xml.push_str("    <url>\n");
        xml.push_str(&format!("        <loc>{}</loc>\n", escape_xml(&loc)));
        xml.push_str(&format!("        <lastmod>{}</lastmod>\n", lastmod));
        xml.push_str(&format!(
            "        <changefreq>{}</changefreq>\n",
            changefreq
        ));
        xml.push_str(&format!("        <priority>{}</priority>\n", priority));
        xml.push_str("    </url>\n");
    }

    xml.push_str("</urlset>\n");

    if let Ok(mut conn) = state.redis().get().await {
        let _: Result<(), _> = conn.set_ex(&cache_key, &xml, SITEMAP_TTL_SECONDS).await;
    }

    Ok(xml)
}
pub async fn get_fandoms_sitemap(state: &AppState, base_url: &str) -> AppResult<String> {
    let clean_base = base_url.trim_end_matches('/');
    let cache_key = format!("sitemap:fandoms:{}", clean_base);

    if let Ok(mut conn) = state.redis().get().await {
        if let Ok(Some(cached)) = conn.get::<_, Option<String>>(&cache_key).await {
            return Ok(cached);
        }
    }

    let rows = sqlx::query_as::<_, SitemapFandomRow>(
        "SELECT slug, created_at FROM fandoms ORDER BY name ASC LIMIT 50000",
    )
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );

    for row in rows {
        let loc = format!("{}/fandoms/{}", clean_base, row.slug);
        let lastmod = row.created_at.format("%Y-%m-%d").to_string();
        xml.push_str("    <url>\n");
        xml.push_str(&format!("        <loc>{}</loc>\n", escape_xml(&loc)));
        xml.push_str(&format!("        <lastmod>{}</lastmod>\n", lastmod));
        xml.push_str("        <changefreq>weekly</changefreq>\n");
        xml.push_str("        <priority>0.7</priority>\n");
        xml.push_str("    </url>\n");
    }

    xml.push_str("</urlset>\n");

    if let Ok(mut conn) = state.redis().get().await {
        let _: Result<(), _> = conn.set_ex(&cache_key, &xml, SITEMAP_TTL_SECONDS).await;
    }

    Ok(xml)
}

pub async fn get_users_sitemap(state: &AppState, base_url: &str) -> AppResult<String> {
    let clean_base = base_url.trim_end_matches('/');
    let cache_key = format!("sitemap:users:{}", clean_base);

    if let Ok(mut conn) = state.redis().get().await {
        if let Ok(Some(cached)) = conn.get::<_, Option<String>>(&cache_key).await {
            return Ok(cached);
        }
    }

    let rows = sqlx::query_as::<_, SitemapUserRow>(
        "SELECT username, likes_list_public, reading_list_public, updated_at FROM users WHERE status = 'active' AND (likes_list_public = true OR reading_list_public = true) ORDER BY updated_at DESC LIMIT 50000"
    )
    .fetch_all(state.db())
    .await
    .map_err(AppError::DatabaseError)?;

    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );

    for row in rows {
        let lastmod = row.updated_at.format("%Y-%m-%d").to_string();

        if row.likes_list_public {
            let loc = format!("{}/users/{}/likes", clean_base, row.username);
            xml.push_str("    <url>\n");
            xml.push_str(&format!("        <loc>{}</loc>\n", escape_xml(&loc)));
            xml.push_str(&format!("        <lastmod>{}</lastmod>\n", lastmod));
            xml.push_str("        <changefreq>weekly</changefreq>\n");
            xml.push_str("        <priority>0.5</priority>\n");
            xml.push_str("    </url>\n");
        }

        if row.reading_list_public {
            let loc = format!("{}/users/{}/reading-list", clean_base, row.username);
            xml.push_str("    <url>\n");
            xml.push_str(&format!("        <loc>{}</loc>\n", escape_xml(&loc)));
            xml.push_str(&format!("        <lastmod>{}</lastmod>\n", lastmod));
            xml.push_str("        <changefreq>weekly</changefreq>\n");
            xml.push_str("        <priority>0.5</priority>\n");
            xml.push_str("    </url>\n");
        }
    }

    xml.push_str("</urlset>\n");

    if let Ok(mut conn) = state.redis().get().await {
        let _: Result<(), _> = conn.set_ex(&cache_key, &xml, SITEMAP_TTL_SECONDS).await;
    }

    Ok(xml)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use shared::models::CompletionStatus;

    #[test]
    fn test_calculate_work_changefreq_and_priority_completed() {
        let now = Utc::now();
        // Completed work, updated 2 months ago, high bayesian score (0.8)
        let updated_at = now - Duration::days(60);
        let (freq, priority) = calculate_work_changefreq_and_priority(
            CompletionStatus::Complete,
            0.8,
            updated_at,
            now,
        );

        // Completed -> yearly changefreq
        assert_eq!(freq, "yearly");
        // Priority: base 0.3 + complete 0.1 + bayes (0.8 * 0.5 = 0.4) = 0.8
        assert_eq!(priority, "0.8");
    }

    #[test]
    fn test_calculate_work_changefreq_and_priority_active_in_progress() {
        let now = Utc::now();
        // In-progress work, updated 2 days ago, bayesian score 0.2
        let updated_at = now - Duration::days(2);
        let (freq, priority) = calculate_work_changefreq_and_priority(
            CompletionStatus::InProgress,
            0.2,
            updated_at,
            now,
        );

        // < 7 days -> daily changefreq
        assert_eq!(freq, "daily");
        // Priority: base 0.3 + fresh 0.1 + bayes (0.2 * 0.5 = 0.1) = 0.5
        assert_eq!(priority, "0.5");
    }

    #[test]
    fn test_calculate_work_changefreq_and_priority_abandoned_dormant() {
        let now = Utc::now();
        // Abandoned work, updated 1 year ago, bayesian score 0.0
        let updated_at = now - Duration::days(365);
        let (freq, priority) = calculate_work_changefreq_and_priority(
            CompletionStatus::Abandoned,
            0.0,
            updated_at,
            now,
        );

        // Abandoned -> yearly changefreq
        assert_eq!(freq, "yearly");
        // Priority: base 0.3 + 0.0 = 0.3
        assert_eq!(priority, "0.3");
    }

    #[test]
    fn test_escape_xml() {
        assert_eq!(
            escape_xml("cats & dogs < '\" >"),
            "cats &amp; dogs &lt; &apos;&quot; &gt;"
        );
    }
}
