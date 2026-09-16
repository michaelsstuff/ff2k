use std::io::{Cursor, Write};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

#[derive(Debug, Clone)]
pub struct WorkExportData {
    pub id: Uuid,
    pub title: String,
    pub summary: String,
    pub rating: String,
    pub language: String,
    pub authors: Vec<String>,
    pub fandoms: Vec<String>,
    pub chapters: Vec<ChapterExportData>,
}

#[derive(Debug, Clone)]
pub struct ChapterExportData {
    pub sequence_number: i32,
    pub title: String,
    pub authors_note_before: Option<String>,
    pub authors_note_after: Option<String>,
    pub content_html: String,
}

pub const DAILY_EXPORT_GENERATION_QUOTA: i64 = 10;

pub async fn check_and_increment_export_quota(
    redis_pool: &deadpool_redis::Pool,
    user_id: Uuid,
) -> Result<(), crate::AppError> {
    let today = chrono::Utc::now().format("%Y%m%d").to_string();
    let redis_key = format!("quota:export:{}:{}", user_id, today);

    let mut conn = redis_pool.get().await.map_err(|e| {
        crate::AppError::InternalServerError(format!("Redis connection error: {}", e))
    })?;

    let count: i64 = deadpool_redis::redis::cmd("INCR")
        .arg(&redis_key)
        .query_async(&mut conn)
        .await
        .map_err(crate::AppError::RedisError)?;

    if count == 1 {
        let _: () = deadpool_redis::redis::cmd("EXPIRE")
            .arg(&redis_key)
            .arg(86400)
            .query_async(&mut conn)
            .await
            .unwrap_or(());
    }

    if count > DAILY_EXPORT_GENERATION_QUOTA {
        return Err(crate::AppError::RateLimitExceeded);
    }

    Ok(())
}

pub async fn decrement_export_quota(
    redis_pool: &deadpool_redis::Pool,
    user_id: Uuid,
) -> Result<(), crate::AppError> {
    let today = chrono::Utc::now().format("%Y%m%d").to_string();
    let redis_key = format!("quota:export:{}:{}", user_id, today);

    let mut conn = redis_pool.get().await.map_err(|e| {
        crate::AppError::InternalServerError(format!("Redis connection error: {}", e))
    })?;

    let count: i64 = deadpool_redis::redis::cmd("DECR")
        .arg(&redis_key)
        .query_async(&mut conn)
        .await
        .unwrap_or(0);

    if count < 0 {
        let _: () = deadpool_redis::redis::cmd("SET")
            .arg(&redis_key)
            .arg(0)
            .query_async(&mut conn)
            .await
            .unwrap_or(());
    }

    Ok(())
}

pub async fn load_work_export_data(
    db: &sqlx::PgPool,
    storage: &crate::BlobStorageClient,
    work_id: Uuid,
) -> Result<Option<WorkExportData>, anyhow::Error> {
    use sqlx::Row;

    let work_row = sqlx::query(
        r#"
        SELECT id, title, summary, rating::text AS rating, language
        FROM works
        WHERE id = $1 AND status = 'published'
        "#,
    )
    .bind(work_id)
    .fetch_optional(db)
    .await?;

    let work_row = match work_row {
        Some(r) => r,
        None => return Ok(None),
    };

    let title: String = work_row.try_get("title")?;
    let summary: String = work_row.try_get("summary")?;
    let rating: String = work_row.try_get("rating")?;
    let language: String = work_row.try_get("language")?;

    let author_rows = sqlx::query(
        r#"
        SELECT u.username
        FROM work_authors wa
        JOIN users u ON wa.user_id = u.id
        WHERE wa.work_id = $1
        ORDER BY wa.is_owner DESC, u.username ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let authors: Vec<String> = author_rows
        .into_iter()
        .filter_map(|r| r.try_get("username").ok())
        .collect();

    let fandom_rows = sqlx::query(
        r#"
        SELECT f.name
        FROM work_fandoms wf
        JOIN fandoms f ON wf.fandom_id = f.id
        WHERE wf.work_id = $1
        ORDER BY f.name ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let fandoms: Vec<String> = fandom_rows
        .into_iter()
        .filter_map(|r| r.try_get("name").ok())
        .collect();

    let chapter_rows = sqlx::query(
        r#"
        SELECT id, sequence_number, title, s3_blob_path, authors_note_before, authors_note_after
        FROM chapters
        WHERE work_id = $1 AND published_at IS NOT NULL
        ORDER BY sequence_number ASC
        "#,
    )
    .bind(work_id)
    .fetch_all(db)
    .await?;

    let mut chapters = Vec::new();
    for row in chapter_rows {
        let seq: i32 = row.try_get("sequence_number")?;
        let ch_title: String = row.try_get("title")?;
        let s3_path: Option<String> = row.try_get("s3_blob_path")?;
        let note_before: Option<String> = row.try_get("authors_note_before")?;
        let note_after: Option<String> = row.try_get("authors_note_after")?;

        let content_html = if let Some(path) = s3_path {
            storage.fetch_chapter_html(&path).await.unwrap_or_default()
        } else {
            String::new()
        };

        chapters.push(ChapterExportData {
            sequence_number: seq,
            title: ch_title,
            authors_note_before: note_before,
            authors_note_after: note_after,
            content_html,
        });
    }

    Ok(Some(WorkExportData {
        id: work_id,
        title,
        summary,
        rating,
        language,
        authors: if authors.is_empty() {
            vec!["Anonymous".to_string()]
        } else {
            authors
        },
        fandoms,
        chapters,
    }))
}

pub async fn handle_compile_epub(
    db: &sqlx::PgPool,
    storage: &crate::BlobStorageClient,
    work_id: Uuid,
) -> Result<(), anyhow::Error> {
    tracing::info!("Compiling EPUB export container for work {}", work_id);

    let data = match load_work_export_data(db, storage, work_id).await? {
        Some(d) => d,
        None => {
            tracing::warn!("Work {} not found or not published, skipping EPUB", work_id);
            return Ok(());
        }
    };

    let title = data.title.clone();
    let epub_bytes = build_epub_buffer(&data)?;
    let key = format!("exports/{}/export.epub", work_id);

    storage
        .upload_export(&key, "application/epub+zip", epub_bytes)
        .await?;

    tracing::info!("EPUB compilation succeeded for '{}' ({})", title, work_id);
    Ok(())
}

pub async fn handle_compile_pdf(
    db: &sqlx::PgPool,
    storage: &crate::BlobStorageClient,
    work_id: Uuid,
) -> Result<(), anyhow::Error> {
    tracing::info!("Compiling PDF export container for work {}", work_id);

    let data = match load_work_export_data(db, storage, work_id).await? {
        Some(d) => d,
        None => {
            tracing::warn!("Work {} not found or not published, skipping PDF", work_id);
            return Ok(());
        }
    };

    let title = data.title.clone();
    let pdf_bytes = build_pdf_buffer(&data)?;
    let key = format!("exports/{}/export.pdf", work_id);

    storage
        .upload_export(&key, "application/pdf", pdf_bytes)
        .await?;

    tracing::info!("PDF compilation succeeded for '{}' ({})", title, work_id);
    Ok(())
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub fn build_epub_buffer(data: &WorkExportData) -> Result<Vec<u8>, anyhow::Error> {
    let mut buffer = Cursor::new(Vec::new());
    let mut zip = ZipWriter::new(&mut buffer);

    let stored_options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let deflated_options =
        SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

    // 1. mimetype (must be first, uncompressed)
    zip.start_file("mimetype", stored_options)?;
    zip.write_all(b"application/epub+zip")?;

    // 2. META-INF/container.xml
    zip.start_file("META-INF/container.xml", deflated_options)?;
    let container_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="EPUB/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    zip.write_all(container_xml.as_bytes())?;

    // 3. EPUB/style.css
    zip.start_file("EPUB/style.css", deflated_options)?;
    let css = r#"@charset "utf-8";
body {
    font-family: "Georgia", "Palatino Linotype", "Book Antiqua", "Palatino", "Times New Roman", serif;
    font-size: 1em;
    line-height: 1.75;
    color: #1a1a1a;
    background-color: #ffffff;
    margin: 4% 6%;
    padding: 0;
}
h1, h2, h3, h4, .work-title, .chapter-title {
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
    font-weight: 700;
    color: #1e1b4b;
    line-height: 1.25;
}
.title-page {
    text-align: center;
    margin: 4em auto 2em auto;
    padding: 0 1em;
}
.work-title {
    font-size: 2.2em;
    margin: 0 0 0.3em 0;
    color: #312e81;
}
.work-author {
    font-size: 1.25em;
    color: #4b5563;
    margin: 0 0 1.5em 0;
    font-style: italic;
}
.ornament {
    margin: 1.8em auto;
    font-size: 1.1em;
    color: #94a3b8;
    letter-spacing: 0.4em;
    text-align: center;
}
.metadata-card {
    background-color: #f8fafc;
    border: 1px solid #e2e8f0;
    border-radius: 8px;
    padding: 1.2em 1.5em;
    margin: 2em auto;
    text-align: left;
    font-size: 0.9em;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
    line-height: 1.6;
}
.metadata-row {
    margin: 0.4em 0;
    color: #334155;
}
.metadata-label {
    font-weight: 600;
    color: #1e293b;
    margin-right: 0.3em;
}
.badge {
    display: inline-block;
    padding: 0.15em 0.5em;
    border-radius: 4px;
    font-size: 0.85em;
    font-weight: 600;
    background-color: #e0e7ff;
    color: #3730a3;
}
.summary-box {
    margin: 2em auto;
    padding: 1.2em 1.5em;
    border-left: 4px solid #6366f1;
    background-color: #f8fafc;
    border-radius: 0 8px 8px 0;
    text-align: left;
    font-size: 0.95em;
}
.summary-box h3 {
    margin: 0 0 0.5em 0;
    font-size: 1.1em;
    color: #312e81;
}
.summary-box p {
    margin: 0;
    color: #334155;
    line-height: 1.6;
}
.footer-brand {
    margin-top: 4em;
    padding-top: 1.5em;
    border-top: 1px solid #e2e8f0;
    font-size: 0.8em;
    color: #94a3b8;
    text-align: center;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
}
.chapter-header {
    text-align: center;
    margin: 3em auto 2em auto;
    padding-bottom: 1.5em;
    border-bottom: 1px solid #e2e8f0;
}
.chapter-num {
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
    font-size: 0.85em;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.15em;
    color: #6366f1;
    margin-bottom: 0.4em;
}
.chapter-title {
    font-size: 1.65em;
    margin: 0;
    color: #0f172a;
}
.authors-note {
    margin: 2em 0;
    padding: 1.2em 1.4em;
    background-color: #f8fafc;
    border-left: 3px solid #6366f1;
    border-radius: 0 6px 6px 0;
    font-style: italic;
    color: #475569;
    font-size: 0.92em;
    line-height: 1.6;
}
.authors-note strong {
    font-style: normal;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif;
    color: #1e293b;
}
.chapter-content {
    margin: 2em 0;
    font-size: 1.05em;
}
.chapter-content p {
    margin: 0 0 1.25em 0;
    text-align: justify;
}
"#;
    zip.write_all(css.as_bytes())?;

    // 4. EPUB/content.opf
    zip.start_file("EPUB/content.opf", deflated_options)?;
    let mut opf = String::new();
    opf.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    opf.push_str("<package xmlns=\"http://www.idpf.org/2007/opf\" unique-identifier=\"pub-id\" version=\"3.0\">\n");
    opf.push_str("  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n");
    opf.push_str(&format!(
        "    <dc:identifier id=\"pub-id\">urn:uuid:{}</dc:identifier>\n",
        data.id
    ));
    opf.push_str(&format!(
        "    <dc:title>{}</dc:title>\n",
        escape_xml(&data.title)
    ));
    for author in &data.authors {
        opf.push_str(&format!(
            "    <dc:creator>{}</dc:creator>\n",
            escape_xml(author)
        ));
    }
    opf.push_str(&format!(
        "    <dc:language>{}</dc:language>\n",
        escape_xml(&data.language)
    ));
    opf.push_str(&format!(
        "    <dc:description>{}</dc:description>\n",
        escape_xml(&data.summary)
    ));
    opf.push_str("    <meta property=\"dcterms:modified\">2026-09-08T00:00:00Z</meta>\n");
    opf.push_str("  </metadata>\n");

    opf.push_str("  <manifest>\n");
    opf.push_str("    <item id=\"css\" href=\"style.css\" media-type=\"text/css\"/>\n");
    opf.push_str("    <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n");
    opf.push_str(
        "    <item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n",
    );
    opf.push_str(
        "    <item id=\"title\" href=\"title.xhtml\" media-type=\"application/xhtml+xml\"/>\n",
    );
    for ch in &data.chapters {
        opf.push_str(&format!(
            "    <item id=\"chapter_{}\" href=\"chapter_{}.xhtml\" media-type=\"application/xhtml+xml\"/>\n",
            ch.sequence_number, ch.sequence_number
        ));
    }
    opf.push_str("  </manifest>\n");

    opf.push_str("  <spine toc=\"ncx\">\n");
    opf.push_str("    <itemref idref=\"title\"/>\n");
    for ch in &data.chapters {
        opf.push_str(&format!(
            "    <itemref idref=\"chapter_{}\"/>\n",
            ch.sequence_number
        ));
    }
    opf.push_str("  </spine>\n");
    opf.push_str("</package>\n");
    zip.write_all(opf.as_bytes())?;

    // 5. EPUB/toc.ncx
    zip.start_file("EPUB/toc.ncx", deflated_options)?;
    let mut ncx = String::new();
    ncx.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    ncx.push_str("<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\n");
    ncx.push_str(&format!(
        "  <head><meta name=\"dtb:uid\" content=\"urn:uuid:{}\"/></head>\n",
        data.id
    ));
    ncx.push_str(&format!(
        "  <docTitle><text>{}</text></docTitle>\n  <navMap>\n",
        escape_xml(&data.title)
    ));
    ncx.push_str("    <navPoint id=\"navPoint-1\" playOrder=\"1\"><navLabel><text>Cover &amp; Info</text></navLabel><content src=\"title.xhtml\"/></navPoint>\n");
    for (play_order, ch) in (2..).zip(&data.chapters) {
        ncx.push_str(&format!(
            "    <navPoint id=\"navPoint-{}\" playOrder=\"{}\"><navLabel><text>Chapter {}: {}</text></navLabel><content src=\"chapter_{}.xhtml\"/></navPoint>\n",
            play_order, play_order, ch.sequence_number, escape_xml(&ch.title), ch.sequence_number
        ));
    }
    ncx.push_str("  </navMap>\n</ncx>\n");
    zip.write_all(ncx.as_bytes())?;

    // 6. EPUB/nav.xhtml
    zip.start_file("EPUB/nav.xhtml", deflated_options)?;
    let mut nav = String::new();
    nav.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\">\n<head><title>Table of Contents</title><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head>\n<body>\n<nav epub:type=\"toc\" id=\"toc\">\n<h1>Table of Contents</h1>\n<ol>\n");
    nav.push_str("  <li><a href=\"title.xhtml\">Cover &amp; Info</a></li>\n");
    for ch in &data.chapters {
        nav.push_str(&format!(
            "  <li><a href=\"chapter_{}.xhtml\">Chapter {}: {}</a></li>\n",
            ch.sequence_number,
            ch.sequence_number,
            escape_xml(&ch.title)
        ));
    }
    nav.push_str("</ol>\n</nav>\n</body>\n</html>\n");
    zip.write_all(nav.as_bytes())?;

    // 7. EPUB/title.xhtml
    zip.start_file("EPUB/title.xhtml", deflated_options)?;
    let mut title_page = String::new();
    title_page.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\">\n");
    title_page.push_str(&format!(
        "<head><title>{}</title><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head>\n<body>\n<div class=\"title-page\">\n<h1 class=\"work-title\">{}</h1>\n<div class=\"work-author\">by {}</div>\n<div class=\"ornament\">&#10022; &#10022; &#10022;</div>\n",
        escape_xml(&data.title),
        escape_xml(&data.title),
        escape_xml(&data.authors.join(", "))
    ));

    title_page.push_str("<div class=\"metadata-card\">\n");
    if !data.fandoms.is_empty() {
        title_page.push_str(&format!(
            "<div class=\"metadata-row\"><span class=\"metadata-label\">Fandoms:</span> {}</div>\n",
            escape_xml(&data.fandoms.join(", "))
        ));
    }
    title_page.push_str(&format!(
        "<div class=\"metadata-row\"><span class=\"metadata-label\">Rating:</span> <span class=\"badge\">{}</span> &nbsp;&bull;&nbsp; <span class=\"metadata-label\">Language:</span> {}</div>\n",
        escape_xml(&data.rating),
        escape_xml(&data.language)
    ));
    title_page.push_str(&format!(
        "<div class=\"metadata-row\"><span class=\"metadata-label\">Chapters:</span> {}</div>\n",
        data.chapters.len()
    ));
    title_page.push_str("</div>\n");

    title_page.push_str(&format!(
        "<div class=\"summary-box\">\n<h3>Summary</h3>\n<p>{}</p>\n</div>\n<div class=\"footer-brand\">Archived &amp; Published on FF2K &bull; Digital Edition</div>\n</div>\n</body>\n</html>\n",
        escape_xml(&data.summary)
    ));
    zip.write_all(title_page.as_bytes())?;

    // 8. Chapters
    for ch in &data.chapters {
        zip.start_file(
            format!("EPUB/chapter_{}.xhtml", ch.sequence_number),
            deflated_options,
        )?;
        let mut ch_page = String::new();
        ch_page.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\">\n");
        ch_page.push_str(&format!(
            "<head><title>Chapter {}: {}</title><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head>\n<body>\n<div class=\"chapter-header\">\n<div class=\"chapter-num\">Chapter {}</div>\n<h2 class=\"chapter-title\">{}</h2>\n</div>\n",
            ch.sequence_number,
            escape_xml(&ch.title),
            ch.sequence_number,
            escape_xml(&ch.title)
        ));

        if let Some(ref note) = ch.authors_note_before {
            if !note.trim().is_empty() {
                ch_page.push_str(&format!(
                    "<div class=\"authors-note\"><strong>Author's Note:</strong> {}</div>\n",
                    escape_xml(note)
                ));
            }
        }

        ch_page.push_str("<div class=\"chapter-content\">\n");
        let clean_html = crate::content::sanitize_html(&ch.content_html);
        let sanitized = clean_html.replace("<br>", "<br/>").replace("<hr>", "<hr/>");
        ch_page.push_str(&sanitized);
        ch_page.push_str("\n</div>\n");

        if let Some(ref note) = ch.authors_note_after {
            if !note.trim().is_empty() {
                ch_page.push_str(&format!(
                    "<div class=\"authors-note\"><strong>End Note:</strong> {}</div>\n",
                    escape_xml(note)
                ));
            }
        }

        ch_page.push_str("</body>\n</html>\n");
        zip.write_all(ch_page.as_bytes())?;
    }

    zip.finish()?;
    Ok(buffer.into_inner())
}

pub fn escape_typst_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '[' => escaped.push_str("\\["),
            ']' => escaped.push_str("\\]"),
            '#' => escaped.push_str("\\#"),
            '$' => escaped.push_str("\\$"),
            '*' => escaped.push_str("\\*"),
            '_' => escaped.push_str("\\_"),
            '<' => escaped.push_str("\\<"),
            '>' => escaped.push_str("\\>"),
            '@' => escaped.push_str("\\@"),
            '`' => escaped.push_str("\\`"),
            _ => escaped.push(c),
        }
    }
    escaped
}

pub fn html_to_typst(html: &str) -> String {
    let mut result = String::with_capacity(html.len());
    let mut current_tag = String::new();
    let mut in_tag = false;
    let mut text_buf = String::new();

    let flush_text = |buf: &mut String, res: &mut String| {
        if !buf.is_empty() {
            res.push_str(&escape_typst_text(buf));
            buf.clear();
        }
    };

    for c in html.chars() {
        if c == '<' {
            flush_text(&mut text_buf, &mut result);
            in_tag = true;
            current_tag.clear();
        } else if c == '>' {
            in_tag = false;
            let tag = current_tag.trim().to_lowercase();
            match tag.as_str() {
                "b" | "strong" => result.push('*'),
                "/b" | "/strong" => result.push('*'),
                "i" | "em" => result.push('_'),
                "/i" | "/em" => result.push('_'),
                "p" => result.push_str("\n\n"),
                "/p" => result.push_str("\n\n"),
                "br" | "br/" | "br /" => result.push_str(" \\\n"),
                "hr" | "hr/" | "hr /" => {
                    result.push_str("\n#line(length: 100%, stroke: 0.5pt + luma(180))\n")
                }
                "h1" => result.push_str("\n#text(size: 16pt, weight: \"bold\")["),
                "/h1" => result.push_str("]\n"),
                "h2" => result.push_str("\n#text(size: 14pt, weight: \"bold\")["),
                "/h2" => result.push_str("]\n"),
                "h3" => result.push_str("\n#text(size: 12pt, weight: \"bold\")["),
                "/h3" => result.push_str("]\n"),
                "blockquote" => result
                    .push_str("\n#block(inset: (left: 12pt), stroke: (left: 2pt + luma(160)))["),
                "/blockquote" => result.push_str("]\n"),
                _ => {}
            }
        } else if in_tag {
            current_tag.push(c);
        } else {
            text_buf.push(c);
        }
    }
    flush_text(&mut text_buf, &mut result);
    result
}

pub fn generate_typst_source(data: &WorkExportData) -> String {
    let mut doc = String::new();
    doc.push_str(
        r#"
#set page(
  paper: "a4",
  margin: (top: 2.5cm, bottom: 2.5cm, left: 2.5cm, right: 2.5cm),
  header: align(right)[#text(size: 8pt, fill: luma(120))[FF2K DIGITAL EDITION]],
  footer: align(center)[#context text(size: 8pt, fill: luma(120))[Page #counter(page).display()]],
)
#set par(justify: true, leading: 0.75em)
#set text(size: 10.5pt)

"#,
    );

    // Title & Authors
    doc.push_str("#align(center)[\n");
    doc.push_str("  #v(2cm)\n");
    doc.push_str(&format!(
        "  #text(size: 22pt, weight: \"bold\", fill: rgb(\"#1e1b4b\"))[{}]\n",
        escape_typst_text(&data.title)
    ));
    doc.push_str("  #v(0.4cm)\n");
    doc.push_str(&format!(
        "  #text(size: 13pt, style: \"italic\", fill: rgb(\"#4b5563\"))[by {}]\n",
        escape_typst_text(&data.authors.join(", "))
    ));
    doc.push_str("  #v(1cm)\n");
    doc.push_str("]\n\n");

    // Metadata card
    doc.push_str("#rect(width: 100%, fill: rgb(\"#f8fafc\"), stroke: 1pt + rgb(\"#e2e8f0\"), radius: 4pt, inset: 12pt)[\n");
    if !data.fandoms.is_empty() {
        doc.push_str(&format!(
            "  *Fandoms:* {} \\\n",
            escape_typst_text(&data.fandoms.join(", "))
        ));
    }
    doc.push_str(&format!(
        "  *Rating:* {} | *Language:* {} | *Chapters:* {}\n",
        escape_typst_text(&data.rating),
        escape_typst_text(&data.language),
        data.chapters.len()
    ));
    doc.push_str("]\n\n");

    // Summary
    if !data.summary.trim().is_empty() {
        doc.push_str("#v(0.5cm)\n");
        doc.push_str("#block(width: 100%, fill: rgb(\"#f8fafc\"), stroke: (left: 3pt + rgb(\"#6366f1\")), inset: 12pt, radius: (right: 4pt))[\n");
        doc.push_str("  #text(weight: \"bold\", size: 11pt, fill: rgb(\"#312e81\"))[Summary] \\\n");
        doc.push_str(&escape_typst_text(&data.summary));
        doc.push_str("\n]\n");
    }

    doc.push_str("\n#pagebreak()\n\n");

    // Chapters
    for (i, ch) in data.chapters.iter().enumerate() {
        if i > 0 {
            doc.push_str("\n#pagebreak()\n\n");
        }
        doc.push_str(&format!(
            "#align(center)[\n  #text(size: 10pt, weight: \"bold\", fill: rgb(\"#6366f1\"))[CHAPTER {}] \\\n  #text(size: 18pt, weight: \"bold\", fill: rgb(\"#0f172a\"))[{}]\n]\n#v(0.6cm)\n\n",
            ch.sequence_number,
            escape_typst_text(&ch.title)
        ));

        if let Some(ref note) = ch.authors_note_before {
            if !note.trim().is_empty() {
                doc.push_str("#block(width: 100%, fill: rgb(\"#f8fafc\"), stroke: (left: 3pt + rgb(\"#6366f1\")), inset: 10pt, radius: (right: 4pt))[\n");
                doc.push_str("  #text(style: \"italic\")[*Author's Note:* ");
                doc.push_str(&escape_typst_text(note));
                doc.push_str("]\n]\n#v(0.4cm)\n\n");
            }
        }

        let clean_html = crate::content::sanitize_html(&ch.content_html);
        let typst_body = html_to_typst(&clean_html);
        doc.push_str(&typst_body);
        doc.push_str("\n\n");

        if let Some(ref note) = ch.authors_note_after {
            if !note.trim().is_empty() {
                doc.push_str("\n#v(0.4cm)\n");
                doc.push_str("#block(width: 100%, fill: rgb(\"#f8fafc\"), stroke: (left: 3pt + rgb(\"#6366f1\")), inset: 10pt, radius: (right: 4pt))[\n");
                doc.push_str("  #text(style: \"italic\")[*End Note:* ");
                doc.push_str(&escape_typst_text(note));
                doc.push_str("]\n]\n\n");
            }
        }
    }

    doc
}

pub fn build_pdf_buffer(data: &WorkExportData) -> Result<Vec<u8>, anyhow::Error> {
    let typst_src = generate_typst_source(data);

    let template = typst_as_lib::TypstEngine::builder()
        .main_file(typst_src)
        .search_fonts_with(typst_as_lib::typst_kit_options::TypstKitFontOptions::default())
        .build();

    let doc = template
        .compile()
        .output
        .map_err(|e| anyhow::anyhow!("Typst compilation error: {:?}", e))?;

    let pdf = typst_pdf::pdf(&doc, &typst_pdf::PdfOptions::default())
        .map_err(|e| anyhow::anyhow!("Typst PDF generation error: {:?}", e))?;

    Ok(pdf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_epub_and_pdf_generation() {
        let work = WorkExportData {
            id: Uuid::new_v4(),
            title: "The Galactic Chronicles".to_string(),
            summary: "A thrilling adventure across the stars.".to_string(),
            rating: "teen".to_string(),
            language: "en".to_string(),
            authors: vec!["Luke Skywalker".to_string()],
            fandoms: vec!["Star Wars".to_string()],
            chapters: vec![
                ChapterExportData {
                    sequence_number: 1,
                    title: "A New Awakening".to_string(),
                    authors_note_before: Some("Enjoy the story!".to_string()),
                    authors_note_after: Some("Thanks for reading.".to_string()),
                    content_html: "<p>The twin suns set over the desert horizon.</p>".to_string(),
                },
                ChapterExportData {
                    sequence_number: 2,
                    title: "The Journey Begins".to_string(),
                    authors_note_before: None,
                    authors_note_after: None,
                    content_html: "<p>The starship blasted into hyperspace at lightspeed.</p>"
                        .to_string(),
                },
            ],
        };

        let epub = build_epub_buffer(&work).expect("EPUB build failed");
        assert!(!epub.is_empty());
        assert_eq!(&epub[0..4], b"PK\x03\x04");

        let pdf = build_pdf_buffer(&work).expect("PDF build failed");
        assert!(!pdf.is_empty());
        assert!(pdf.starts_with(b"%PDF-"));
        // Verify font embedding
        let pdf_str = String::from_utf8_lossy(&pdf);
        assert!(pdf_str.contains("/Type /Font") || pdf_str.contains("/Font"));
    }
}
