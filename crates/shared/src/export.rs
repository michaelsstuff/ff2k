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
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
    zip.write_all(container_xml.as_bytes())?;

    // 3. OEBPS/content.opf
    zip.start_file("OEBPS/content.opf", deflated_options)?;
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

    // 4. OEBPS/toc.ncx
    zip.start_file("OEBPS/toc.ncx", deflated_options)?;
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
    let mut play_order = 2;
    for ch in &data.chapters {
        ncx.push_str(&format!(
            "    <navPoint id=\"navPoint-{}\" playOrder=\"{}\"><navLabel><text>Chapter {}: {}</text></navLabel><content src=\"chapter_{}.xhtml\"/></navPoint>\n",
            play_order, play_order, ch.sequence_number, escape_xml(&ch.title), ch.sequence_number
        ));
        play_order += 1;
    }
    ncx.push_str("  </navMap>\n</ncx>\n");
    zip.write_all(ncx.as_bytes())?;

    // 5. OEBPS/nav.xhtml
    zip.start_file("OEBPS/nav.xhtml", deflated_options)?;
    let mut nav = String::new();
    nav.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\">\n<head><title>Table of Contents</title></head>\n<body>\n<nav epub:type=\"toc\" id=\"toc\">\n<h1>Table of Contents</h1>\n<ol>\n");
    nav.push_str("  <li><a href=\"title.xhtml\">Cover &amp; Summary</a></li>\n");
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

    // 6. OEBPS/title.xhtml
    zip.start_file("OEBPS/title.xhtml", deflated_options)?;
    let mut title_page = String::new();
    title_page.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\">\n");
    title_page.push_str(&format!(
        "<head><title>{}</title></head>\n<body>\n<div style=\"text-align: center; margin: 3em 0;\">\n<h1>{}</h1>\n<h3>by {}</h3>\n",
        escape_xml(&data.title),
        escape_xml(&data.title),
        escape_xml(&data.authors.join(", "))
    ));
    if !data.fandoms.is_empty() {
        title_page.push_str(&format!(
            "<p><strong>Fandoms:</strong> {}</p>\n",
            escape_xml(&data.fandoms.join(", "))
        ));
    }
    title_page.push_str(&format!(
        "<p><strong>Rating:</strong> {} | <strong>Language:</strong> {}</p>\n</div>\n<hr/>\n<div>\n<h3>Summary</h3>\n<p>{}</p>\n</div>\n</body>\n</html>\n",
        escape_xml(&data.rating),
        escape_xml(&data.language),
        escape_xml(&data.summary)
    ));
    zip.write_all(title_page.as_bytes())?;

    // 7. Chapters
    for ch in &data.chapters {
        zip.start_file(
            format!("OEBPS/chapter_{}.xhtml", ch.sequence_number),
            deflated_options,
        )?;
        let mut ch_page = String::new();
        ch_page.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\">\n");
        ch_page.push_str(&format!(
            "<head><title>Chapter {}: {}</title></head>\n<body>\n<h2>Chapter {}: {}</h2>\n",
            ch.sequence_number,
            escape_xml(&ch.title),
            ch.sequence_number,
            escape_xml(&ch.title)
        ));

        if let Some(ref note) = ch.authors_note_before {
            if !note.trim().is_empty() {
                ch_page.push_str(&format!(
                    "<div style=\"font-style: italic; margin-bottom: 1.5em; background-color: #f3f4f6; padding: 0.5em;\"><strong>Author's Note:</strong> {}</div>\n",
                    escape_xml(note)
                ));
            }
        }

        ch_page.push_str("<div class=\"chapter-content\">\n");
        let sanitized = ch
            .content_html
            .replace("<br>", "<br/>")
            .replace("<hr>", "<hr/>");
        ch_page.push_str(&sanitized);
        ch_page.push_str("\n</div>\n");

        if let Some(ref note) = ch.authors_note_after {
            if !note.trim().is_empty() {
                ch_page.push_str(&format!(
                    "<div style=\"font-style: italic; margin-top: 1.5em; background-color: #f3f4f6; padding: 0.5em;\"><strong>End Note:</strong> {}</div>\n",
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

fn strip_html_tags(html: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        if c == '<' {
            in_tag = true;
        } else if c == '>' {
            in_tag = false;
            text.push(' ');
        } else if !in_tag {
            text.push(c);
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn escape_pdf_text(text: &str) -> String {
    let mut escaped = String::new();
    for c in text.chars() {
        match c {
            '(' => escaped.push_str("\\("),
            ')' => escaped.push_str("\\)"),
            '\\' => escaped.push_str("\\\\"),
            '\n' | '\r' => escaped.push(' '),
            _ if c.is_ascii() => escaped.push(c),
            _ => escaped.push('?'),
        }
    }
    escaped
}

fn wrap_text(text: &str, max_chars_per_line: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current_line = String::new();

    for word in text.split_whitespace() {
        if current_line.is_empty() {
            current_line.push_str(word);
        } else if current_line.len() + 1 + word.len() <= max_chars_per_line {
            current_line.push(' ');
            current_line.push_str(word);
        } else {
            lines.push(current_line);
            current_line = word.to_string();
        }
    }

    if !current_line.is_empty() {
        lines.push(current_line);
    }

    lines
}

pub fn build_pdf_buffer(data: &WorkExportData) -> Result<Vec<u8>, anyhow::Error> {
    let mut pages: Vec<String> = Vec::new();

    // 1. Title Page
    let mut title_page = String::new();
    title_page.push_str("BT\n/F2 22 Tf\n50 720 Td\n");
    title_page.push_str(&format!("({}) Tj\n", escape_pdf_text(&data.title)));
    title_page.push_str("ET\n");

    title_page.push_str("BT\n/F1 12 Tf\n50 680 Td\n");
    title_page.push_str(&format!(
        "(by {}) Tj\n",
        escape_pdf_text(&data.authors.join(", "))
    ));
    title_page.push_str("ET\n");

    title_page.push_str("BT\n/F1 10 Tf\n50 640 Td\n");
    if !data.fandoms.is_empty() {
        title_page.push_str(&format!(
            "(Fandoms: {}) Tj\n0 -16 Td\n",
            escape_pdf_text(&data.fandoms.join(", "))
        ));
    }
    title_page.push_str(&format!(
        "(Rating: {}  |  Language: {}) Tj\n0 -24 Td\n",
        escape_pdf_text(&data.rating),
        escape_pdf_text(&data.language)
    ));
    title_page.push_str("(Summary:) Tj\n0 -16 Td\n");
    for line in wrap_text(&data.summary, 75) {
        title_page.push_str(&format!("({}) Tj\n0 -14 Td\n", escape_pdf_text(&line)));
    }
    title_page.push_str("ET\n");
    pages.push(title_page);

    // 2. Chapters
    for ch in &data.chapters {
        let mut current_page = String::new();
        let mut current_y = 750;

        current_page.push_str("BT\n/F2 16 Tf\n50 750 Td\n");
        current_page.push_str(&format!(
            "(Chapter {}: {}) Tj\n",
            ch.sequence_number,
            escape_pdf_text(&ch.title)
        ));
        current_page.push_str("ET\n");
        current_y -= 40;

        if let Some(ref note) = ch.authors_note_before {
            if !note.trim().is_empty() {
                current_page.push_str(&format!("BT\n/F3 10 Tf\n50 {} Td\n", current_y));
                current_page.push_str("(Author Note:) Tj\n");
                for line in wrap_text(note, 80) {
                    current_page.push_str("0 -13 Td\n");
                    current_page.push_str(&format!("({}) Tj\n", escape_pdf_text(&line)));
                    current_y -= 13;
                }
                current_page.push_str("ET\n");
                current_y -= 15;
            }
        }

        let raw_text = strip_html_tags(&ch.content_html);
        let paragraphs: Vec<&str> = raw_text.split("\n\n").collect();

        for para in paragraphs {
            let lines = wrap_text(para, 75);
            if lines.is_empty() {
                continue;
            }

            if current_y < 80 {
                pages.push(current_page);
                current_page = String::new();
                current_y = 750;
            }

            current_page.push_str(&format!("BT\n/F1 10 Tf\n50 {} Td\n", current_y));
            for (idx, line) in lines.iter().enumerate() {
                if idx > 0 {
                    current_page.push_str("0 -14 Td\n");
                }
                current_page.push_str(&format!("({}) Tj\n", escape_pdf_text(line)));
                current_y -= 14;

                if current_y < 80 && idx + 1 < lines.len() {
                    current_page.push_str("ET\n");
                    pages.push(current_page);
                    current_page = String::new();
                    current_y = 750;
                    current_page.push_str(&format!("BT\n/F1 10 Tf\n50 {} Td\n", current_y));
                }
            }
            current_page.push_str("ET\n");
            current_y -= 10;
        }

        if let Some(ref note) = ch.authors_note_after {
            if !note.trim().is_empty() {
                if current_y < 120 {
                    pages.push(current_page);
                    current_page = String::new();
                    current_y = 750;
                }
                current_page.push_str(&format!("BT\n/F3 10 Tf\n50 {} Td\n", current_y));
                current_page.push_str("(End Note:) Tj\n");
                for line in wrap_text(note, 80) {
                    current_page.push_str("0 -13 Td\n");
                    current_page.push_str(&format!("({}) Tj\n", escape_pdf_text(&line)));
                }
                current_page.push_str("ET\n");
            }
        }

        if !current_page.is_empty() {
            pages.push(current_page);
        }
    }

    if pages.is_empty() {
        pages.push("BT\n/F1 12 Tf\n50 750 Td\n(No content available) Tj\nET\n".to_string());
    }
    // Assemble PDF objects
    let mut pdf = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    let mut offsets = Vec::new();

    // 1 0 obj: Catalog
    offsets.push(pdf.len());
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    // 2 0 obj: Pages
    let total_pages = pages.len();
    let mut kids = String::new();
    for i in 0..total_pages {
        let page_obj_num = 6 + i * 2;
        kids.push_str(&format!("{} 0 R ", page_obj_num));
    }

    offsets.push(pdf.len());
    pdf.extend_from_slice(
        format!(
            "2 0 obj\n<< /Type /Pages /Kids [{}] /Count {} >>\nendobj\n",
            kids.trim(),
            total_pages
        )
        .as_bytes(),
    );

    // 3, 4, 5: Fonts
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj\n",
    );
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        b"4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>\nendobj\n",
    );
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        b"5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Oblique /Encoding /WinAnsiEncoding >>\nendobj\n",
    );

    for (i, stream_content) in pages.iter().enumerate() {
        let page_obj_num = 6 + i * 2;
        let content_obj_num = page_obj_num + 1;

        offsets.push(pdf.len());
        pdf.extend_from_slice(
            format!(
                "{} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595.28 841.89] /Contents {} 0 R /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 5 0 R >> >> >>\nendobj\n",
                page_obj_num, content_obj_num
            )
            .as_bytes(),
        );

        offsets.push(pdf.len());
        let stream_bytes = stream_content.as_bytes();
        pdf.extend_from_slice(
            format!(
                "{} 0 obj\n<< /Length {} >>\nstream\n",
                content_obj_num,
                stream_bytes.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(stream_bytes);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
    }

    let xref_offset = pdf.len();
    let total_objects = offsets.len() + 1;
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", total_objects).as_bytes());
    for offset in offsets {
        pdf.extend_from_slice(format!("{:010} 00000 n \n", offset).as_bytes());
    }

    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            total_objects, xref_offset
        )
        .as_bytes(),
    );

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
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n"));
    }
}
