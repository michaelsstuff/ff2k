use ammonia::Builder;
use std::collections::HashSet;

/// Sanitizes HTML content using ammonia to ensure strict safety against XSS attacks
/// while allowing standard literary formatting.
pub fn sanitize_html(input: &str) -> String {
    let mut builder = Builder::default();

    // Set allowed tags for fanfiction content
    let tags: HashSet<&str> = [
        "p",
        "br",
        "hr",
        "b",
        "i",
        "u",
        "s",
        "strong",
        "em",
        "strike",
        "blockquote",
        "span",
        "div",
        "pre",
        "code",
        "sub",
        "sup",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "ul",
        "ol",
        "li",
        "a",
    ]
    .into_iter()
    .collect();

    builder.tags(tags);

    // Clean and sanitize
    builder.clean(input).to_string()
}

/// Calculates word count accurately by stripping HTML tags and counting whitespace-separated words.
pub fn calculate_word_count(html_content: &str) -> i32 {
    let mut in_tag = false;
    let mut text = String::with_capacity(html_content.len());

    for ch in html_content.chars() {
        if ch == '<' {
            in_tag = true;
            text.push(' ');
        } else if ch == '>' {
            in_tag = false;
            text.push(' ');
        } else if !in_tag {
            text.push(ch);
        }
    }

    text.split_whitespace()
        .filter(|word| word.chars().any(|c| c.is_alphanumeric()))
        .count() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_html_sanitization_removes_scripts() {
        let malicious = "<p>Hello <strong>world</strong>!</p><script>alert('xss');</script><img src=x onerror=alert(1)>";
        let clean = sanitize_html(malicious);
        assert!(!clean.contains("<script>"));
        assert!(!clean.contains("onerror"));
        assert!(clean.contains("<p>Hello <strong>world</strong>!</p>"));
    }

    #[test]
    fn test_word_count_calculation() {
        let html = "<p>The quick <em>brown fox</em> jumps over the <strong>lazy dog</strong>.</p>";
        let count = calculate_word_count(html);
        assert_eq!(count, 9);
    }
}
