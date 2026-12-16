//! Deterministic pure-Rust prose stylometry & stratified chunk sampling for FF2K's
//! hybrid recommendation engine.
//!
//! Runs with zero external APIs and O(1) bounded memory/time even on 1M-word epics.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Deterministic stylometric fingerprint of a work's prose.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StylometryProfile {
    /// Fraction of words appearing inside dialogue quotes (`0.0..=1.0`).
    pub dialogue_ratio: f32,
    /// Average sentence length in words (clamped to `3.0..=60.0`).
    pub avg_sentence_length: f32,
    /// Moving-Average Type-Token Ratio (100-word sliding window, `0.0..=1.0`).
    pub lexical_diversity: f32,
    /// Dominant narrative POV outside dialogue: `"first"`, `"second"`, `"third"`, or `"mixed"`.
    pub pov_style: String,
    /// Composite pacing score (`0.0` = slow/meditative, `1.0` = brisk/action-driven).
    pub pacing_index: f32,
    /// Lexicon-based emotional valence (`-1.0` = dark/heavy, `+1.0` = warm/light).
    pub emotional_valence: f32,
    /// Tension/intensity score (`0.0` = calm/cozy, `1.0` = intense/suspenseful).
    pub tension_score: f32,
    /// Total prose words analyzed across sampled chapters.
    pub analyzed_word_count: i32,
}

impl Default for StylometryProfile {
    fn default() -> Self {
        Self {
            dialogue_ratio: 0.25,
            avg_sentence_length: 15.0,
            lexical_diversity: 0.65,
            pov_style: "third".to_string(),
            pacing_index: 0.5,
            emotional_valence: 0.0,
            tension_score: 0.3,
            analyzed_word_count: 0,
        }
    }
}

/// Evenly selects up to `max_samples` indices across `0..total`, always preserving
/// the opening (`0`) and latest (`total - 1`) chapters when `total > 1`.
pub fn select_stratified_indices(total: usize, max_samples: usize) -> Vec<usize> {
    if total == 0 || max_samples == 0 {
        return Vec::new();
    }
    if total <= max_samples {
        return (0..total).collect();
    }
    if max_samples == 1 {
        return vec![0];
    }

    let mut out = Vec::with_capacity(max_samples);
    let step = (total - 1) as f64 / (max_samples - 1) as f64;
    for i in 0..max_samples {
        let idx = ((i as f64) * step).round() as usize;
        let clamped = idx.min(total - 1);
        if out.last().copied() != Some(clamped) {
            out.push(clamped);
        }
    }
    out
}

/// Strips sanitized chapter HTML down to clean plain text while preserving paragraph breaks
/// and common typography/quotes for dialogue and sentence detection.
pub fn strip_html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag_buf = String::new();

    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag_buf.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let tag_lower = tag_buf
                    .trim()
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(
                    tag_lower.as_str(),
                    "p" | "br" | "div" | "h1" | "h2" | "h3" | "h4" | "li" | "blockquote" | "hr"
                ) {
                    out.push('\n');
                }
            }
            _ if in_tag => {
                tag_buf.push(ch);
            }
            _ => out.push(ch),
        }
    }

    // Decode common HTML entities cleanly without pulling extra dependencies
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&ldquo;", "“")
        .replace("&rdquo;", "”")
        .replace("&lsquo;", "‘")
        .replace("&rsquo;", "’")
        .replace("&mdash;", " — ")
        .replace("&ndash;", " – ")
        .replace("&hellip;", "...")
}

/// Extracts up to `max_words` words from `text` starting at `word_offset`, normalized to single spaces.
fn slice_words(text: &str, word_offset: usize, max_words: usize) -> String {
    text.split_whitespace()
        .skip(word_offset)
        .take(max_words)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Builds stratified text chunks (with weights) for local semantic embedding (`intfloat/multilingual-e5-small`).
///
/// - Chunk 0 (`weight = 2.0`): Structured metadata anchor (Title, Fandoms, Tags, Moods, Summary).
/// - Chunks 1..K (`weight = 1.0`): Up to `max_prose_chunks` evenly spaced ~300-word passages
///   spanning the full narrative arc (beginning, middle, climax/latest), guaranteeing O(1) cost
///   even for 1,000,000-word epics.
#[allow(clippy::too_many_arguments)]
pub fn build_embedding_chunks(
    title: &str,
    summary: &str,
    fandoms: &[String],
    tags: &[String],
    moods: &[String],
    chapter_htmls: &[String],
    max_prose_chunks: usize,
    use_e5_passage_prefix: bool,
) -> Vec<(String, f32)> {
    let prefix = if use_e5_passage_prefix {
        "passage: "
    } else {
        ""
    };
    let mut chunks: Vec<(String, f32)> = Vec::new();

    // 1. Metadata anchor chunk (2.0x weight)
    let mut meta_parts = Vec::new();
    if !title.trim().is_empty() {
        meta_parts.push(format!("Title: {}", title.trim()));
    }
    if !fandoms.is_empty() {
        meta_parts.push(format!("Fandom: {}", fandoms.join(", ")));
    }
    if !moods.is_empty() {
        meta_parts.push(format!("Mood: {}", moods.join(", ")));
    }
    if !tags.is_empty() {
        let bounded_tags: Vec<&str> = tags.iter().take(20).map(String::as_str).collect();
        meta_parts.push(format!("Tags: {}", bounded_tags.join(", ")));
    }
    if !summary.trim().is_empty() {
        meta_parts.push(format!("Summary: {}", slice_words(summary, 0, 220)));
    }
    let meta_text = slice_words(&meta_parts.join(". "), 0, 320);
    if !meta_text.is_empty() {
        chunks.push((format!("{}{}", prefix, meta_text), 2.0));
    }

    if chapter_htmls.is_empty() || max_prose_chunks == 0 {
        return chunks;
    }

    // 2. Stratified prose chunks across chapters (or within a single chapter)
    let chunk_words = 300;
    if chapter_htmls.len() == 1 {
        let plain = strip_html_to_text(&chapter_htmls[0]);
        let words: Vec<&str> = plain.split_whitespace().collect();
        let total_words = words.len();
        if total_words > 0 {
            let slots = if total_words < 450 {
                1
            } else if total_words < 1200 {
                2
            } else {
                3.min(max_prose_chunks)
            };
            for slot in 0..slots {
                let start = if slots == 1 {
                    0
                } else {
                    let max_start = total_words.saturating_sub(chunk_words);
                    (max_start * slot) / (slots - 1)
                };
                let excerpt = words
                    .iter()
                    .skip(start)
                    .take(chunk_words)
                    .copied()
                    .collect::<Vec<_>>()
                    .join(" ");
                if !excerpt.is_empty() {
                    chunks.push((format!("{}{}", prefix, excerpt), 1.0));
                }
            }
        }
    } else {
        let selected = select_stratified_indices(chapter_htmls.len(), max_prose_chunks);
        for (pos, &idx) in selected.iter().enumerate() {
            let plain = strip_html_to_text(&chapter_htmls[idx]);
            let total_words = plain.split_whitespace().count();
            if total_words < 20 {
                continue;
            }
            // For middle chapters that are long, skip the first ~10% to avoid brief recap headers
            let offset = if pos > 0 && total_words > 800 {
                (total_words / 10).min(150)
            } else {
                0
            };
            let excerpt = slice_words(&plain, offset, chunk_words);
            if !excerpt.is_empty() {
                chunks.push((format!("{}{}", prefix, excerpt), 1.0));
            }
        }
    }

    chunks
}

/// Computes weighted mean pooling followed by L2 normalization across chunk embeddings.
pub fn weighted_mean_pool_l2_normalize(vectors: &[(Vec<f32>, f32)]) -> Option<Vec<f32>> {
    let dim = vectors.first()?.0.len();
    if dim == 0 {
        return None;
    }

    let mut acc = vec![0.0_f64; dim];
    let mut total_weight = 0.0_f64;

    for (vec, weight) in vectors {
        if vec.len() != dim || *weight <= 0.0 {
            continue;
        }
        let w = f64::from(*weight);
        for (a, &v) in acc.iter_mut().zip(vec.iter()) {
            *a += f64::from(v) * w;
        }
        total_weight += w;
    }

    if total_weight <= 0.0 {
        return None;
    }

    for a in &mut acc {
        *a /= total_weight;
    }

    let norm = acc.iter().map(|v| v * v).sum::<f64>().sqrt();
    if norm <= 1e-12 {
        return None;
    }

    Some(acc.into_iter().map(|v| (v / norm) as f32).collect())
}

/// Formats a dense embedding slice into pgvector's text literal `"[v1,v2,...]"`.
pub fn format_pgvector(vec: &[f32]) -> String {
    let mut out = String::with_capacity(vec.len() * 10 + 2);
    out.push('[');
    for (i, v) in vec.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        use std::fmt::Write;
        let _ = write!(out, "{:.6}", v);
    }
    out.push(']');
    out
}

const POSITIVE_WORDS: &[&str] = &[
    "warm",
    "warmth",
    "smile",
    "smiled",
    "smiling",
    "laugh",
    "laughed",
    "laughing",
    "laughter",
    "gentle",
    "gently",
    "soft",
    "softly",
    "cozy",
    "comfort",
    "comforting",
    "safe",
    "safety",
    "home",
    "love",
    "loved",
    "loving",
    "tender",
    "sweet",
    "sunlight",
    "happy",
    "happiness",
    "joy",
    "joyful",
    "peace",
    "peaceful",
    "bright",
    "hope",
    "hopeful",
    "kiss",
    "kissed",
    "hug",
    "hugged",
    "tea",
    "coffee",
    "blanket",
    "chuckle",
    "chuckled",
    "grin",
    "grinned",
    "delight",
    "fond",
    "fondly",
    "relieved",
    "relief",
    "kind",
    "kindness",
    "friendly",
    "cheerful",
    "amused",
    "playful",
    "serene",
    "calm",
    "heal",
    "healing",
];

const DARK_WORDS: &[&str] = &[
    "blood",
    "bloody",
    "bleed",
    "bleeding",
    "wound",
    "wounded",
    "scar",
    "scars",
    "death",
    "dead",
    "die",
    "dying",
    "kill",
    "killed",
    "murder",
    "corpse",
    "shadow",
    "shadows",
    "dark",
    "darkness",
    "cold",
    "grief",
    "mourn",
    "mourning",
    "sorrow",
    "pain",
    "painful",
    "agony",
    "scream",
    "screamed",
    "tears",
    "crying",
    "wept",
    "sob",
    "sobbed",
    "broken",
    "shattered",
    "betray",
    "betrayal",
    "nightmare",
    "haunted",
    "ghost",
    "fear",
    "afraid",
    "terror",
    "horrified",
    "dread",
    "ash",
    "ashes",
    "ruin",
    "ruined",
    "despair",
    "hollow",
    "numb",
    "lonely",
    "loneliness",
    "bitter",
    "cruel",
    "guilt",
    "shame",
    "grave",
    "curse",
    "cursed",
    "blade",
    "knife",
    "gun",
    "poison",
    "rage",
    "fury",
    "vengeance",
    "trapped",
];

const TENSION_WORDS: &[&str] = &[
    "suddenly",
    "breathless",
    "heart",
    "pulse",
    "racing",
    "pounded",
    "urgent",
    "danger",
    "dangerous",
    "threat",
    "warning",
    "run",
    "running",
    "fled",
    "chase",
    "chased",
    "strike",
    "struck",
    "dodge",
    "dodged",
    "fight",
    "fighting",
    "battle",
    "war",
    "explosion",
    "shatter",
    "shattered",
    "crack",
    "snap",
    "snapped",
    "frozen",
    "froze",
    "tremble",
    "trembling",
    "panic",
    "panicked",
    "trap",
    "ambush",
    "secret",
    "secrets",
    "hidden",
    "whisper",
    "whispered",
    "stalk",
    "watching",
    "suspicion",
    "suspect",
    "clue",
    "mystery",
    "conspiracy",
    "assassin",
    "kill",
    "blade",
    "weapon",
    "fire",
    "smoke",
    "scream",
    "rush",
    "rushed",
    "collide",
    "urgent",
    "desperate",
    "desperately",
    "tight",
    "sharp",
    "edge",
];

/// Runs deterministic stylometry across up to 16 evenly spaced chapters (capped at 4,000 words/chapter).
pub fn analyze_prose(chapter_htmls: &[String]) -> StylometryProfile {
    if chapter_htmls.is_empty() {
        return StylometryProfile::default();
    }

    let positive_set: HashSet<&str> = POSITIVE_WORDS.iter().copied().collect();
    let dark_set: HashSet<&str> = DARK_WORDS.iter().copied().collect();
    let tension_set: HashSet<&str> = TENSION_WORDS.iter().copied().collect();

    let indices = select_stratified_indices(chapter_htmls.len(), 16);

    let mut all_tokens: Vec<String> = Vec::new();
    let mut dialogue_words: usize = 0;
    let mut total_words: usize = 0;
    let mut sentence_count: usize = 0;
    let mut short_sentences: usize = 0;
    let mut exclamations: usize = 0;

    let mut first_person: usize = 0;
    let mut second_person: usize = 0;
    let mut third_person: usize = 0;

    let mut pos_hits: usize = 0;
    let mut dark_hits: usize = 0;
    let mut tension_hits: usize = 0;

    const MAX_WORDS_PER_CHAPTER: usize = 4_000;

    for &idx in &indices {
        let plain = strip_html_to_text(&chapter_htmls[idx]);
        let mut in_dialogue = false;
        let mut chapter_words: usize = 0;
        let mut current_sentence_words: usize = 0;

        for raw_token in plain.split_whitespace() {
            if chapter_words >= MAX_WORDS_PER_CHAPTER {
                break;
            }

            // Detect opening quotes
            let starts_quote = raw_token.starts_with('"')
                || raw_token.starts_with('“')
                || raw_token.starts_with('„');
            let ends_quote =
                raw_token.ends_with('"') || raw_token.ends_with('”') || raw_token.ends_with('“');

            if starts_quote && !in_dialogue {
                in_dialogue = true;
            }

            let ends_sentence = raw_token.ends_with('.')
                || raw_token.ends_with('!')
                || raw_token.ends_with('?')
                || raw_token.ends_with(".\"")
                || raw_token.ends_with("!\"")
                || raw_token.ends_with("?\"")
                || raw_token.ends_with(".“")
                || raw_token.ends_with(".“")
                || raw_token.ends_with(".”")
                || raw_token.ends_with("!”")
                || raw_token.ends_with("?”");

            if raw_token.contains('!') {
                exclamations += 1;
            }

            let cleaned: String = raw_token
                .chars()
                .filter(|c| c.is_alphabetic() || *c == '\'' || *c == '’')
                .collect::<String>()
                .replace('’', "'")
                .trim_matches('\'')
                .to_lowercase();

            if !cleaned.is_empty() {
                total_words += 1;
                chapter_words += 1;
                current_sentence_words += 1;

                if in_dialogue {
                    dialogue_words += 1;
                } else {
                    // POV detection strictly on narration outside dialogue
                    match cleaned.as_str() {
                        "i" | "me" | "my" | "mine" | "myself" | "i'm" | "i've" | "i'd" | "i'll" => {
                            first_person += 1;
                        }
                        "you" | "your" | "yours" | "yourself" | "you're" | "you've" | "you'd" => {
                            second_person += 1;
                        }
                        "he" | "him" | "his" | "himself" | "she" | "her" | "hers" | "herself"
                        | "they" | "them" | "their" | "theirs" | "he's" | "she's" | "they're" => {
                            third_person += 1;
                        }
                        _ => {}
                    }
                }

                if positive_set.contains(cleaned.as_str()) {
                    pos_hits += 1;
                }
                if dark_set.contains(cleaned.as_str()) {
                    dark_hits += 1;
                }
                if tension_set.contains(cleaned.as_str()) {
                    tension_hits += 1;
                }

                all_tokens.push(cleaned);
            }

            if ends_sentence && current_sentence_words > 0 {
                sentence_count += 1;
                if current_sentence_words <= 8 {
                    short_sentences += 1;
                }
                current_sentence_words = 0;
            }

            if ends_quote && in_dialogue {
                // Only toggle off if it's not a single opening quote token
                if !(starts_quote && raw_token.chars().count() <= 1) {
                    in_dialogue = false;
                }
            }
        }

        if current_sentence_words > 0 {
            sentence_count += 1;
            if current_sentence_words <= 8 {
                short_sentences += 1;
            }
        }
    }

    if total_words == 0 {
        return StylometryProfile::default();
    }

    let dialogue_ratio = (dialogue_words as f32 / total_words as f32).clamp(0.0, 1.0);
    let avg_sentence_length = (total_words as f32 / sentence_count.max(1) as f32).clamp(3.0, 60.0);

    // Length-invariant MATTR (window = 100 words)
    let lexical_diversity = compute_mattr(&all_tokens, 100);

    // POV classification
    let pov_total = first_person + second_person + third_person;
    let pov_style = if pov_total < 4 {
        "third".to_string()
    } else {
        let f_share = first_person as f32 / pov_total as f32;
        let s_share = second_person as f32 / pov_total as f32;
        let t_share = third_person as f32 / pov_total as f32;
        if f_share >= 0.55 {
            "first".to_string()
        } else if s_share >= 0.45 {
            "second".to_string()
        } else if t_share >= 0.55 {
            "third".to_string()
        } else {
            "mixed".to_string()
        }
    };

    // Emotional valence (-1.0 = dark, +1.0 = warm)
    let affective_total = pos_hits + dark_hits;
    let emotional_valence = if affective_total == 0 {
        0.0
    } else {
        let raw = (pos_hits as f32 - dark_hits as f32) / (affective_total as f32 + 3.0);
        raw.clamp(-1.0, 1.0)
    };

    // Tension score (0.0..=1.0)
    let tension_density = (tension_hits as f32 / (total_words as f32 / 100.0).max(1.0)) / 3.5;
    let dark_density = (dark_hits as f32 / (total_words as f32 / 100.0).max(1.0)) / 4.5;
    let excl_density = (exclamations as f32 / sentence_count.max(1) as f32).min(0.5);
    let tension_score =
        (0.55 * tension_density + 0.30 * dark_density + 0.15 * (excl_density * 2.0))
            .clamp(0.0, 1.0);

    // Pacing index (0.0 = slow meditative, 1.0 = brisk/fast)
    let short_sentence_ratio = short_sentences as f32 / sentence_count.max(1) as f32;
    let sentence_speed = ((28.0 - avg_sentence_length) / 22.0).clamp(0.0, 1.0);
    let pacing_index = (0.35 * sentence_speed
        + 0.25 * short_sentence_ratio
        + 0.25 * dialogue_ratio
        + 0.15 * tension_score)
        .clamp(0.0, 1.0);

    StylometryProfile {
        dialogue_ratio,
        avg_sentence_length,
        lexical_diversity,
        pov_style,
        pacing_index,
        emotional_valence,
        tension_score,
        analyzed_word_count: total_words as i32,
    }
}

/// Moving-Average Type-Token Ratio (MATTR) for length-invariant lexical diversity.
fn compute_mattr(tokens: &[String], window: usize) -> f32 {
    if tokens.is_empty() {
        return 0.5;
    }
    if tokens.len() <= window {
        let unique: HashSet<&str> = tokens.iter().map(String::as_str).collect();
        return (unique.len() as f32 / tokens.len() as f32).clamp(0.0, 1.0);
    }

    use std::collections::HashMap;
    let mut counts: HashMap<&str, usize> = HashMap::with_capacity(window);
    for tok in &tokens[..window] {
        *counts.entry(tok.as_str()).or_insert(0) += 1;
    }

    let mut sum_ttr = counts.len() as f64 / window as f64;
    let steps = tokens.len() - window;

    for i in 0..steps {
        let outgoing = tokens[i].as_str();
        if let Some(c) = counts.get_mut(outgoing) {
            *c -= 1;
            if *c == 0 {
                counts.remove(outgoing);
            }
        }
        let incoming = tokens[i + window].as_str();
        *counts.entry(incoming).or_insert(0) += 1;
        sum_ttr += counts.len() as f64 / window as f64;
    }

    (sum_ttr / (steps + 1) as f64).clamp(0.0, 1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stratified_indices_covers_entire_arc() {
        assert_eq!(select_stratified_indices(0, 10), Vec::<usize>::new());
        assert_eq!(select_stratified_indices(3, 10), vec![0, 1, 2]);
        let epic = select_stratified_indices(120, 12);
        assert_eq!(epic.len(), 12);
        assert_eq!(epic.first(), Some(&0));
        assert_eq!(epic.last(), Some(&119));
        // Strictly increasing
        for pair in epic.windows(2) {
            assert!(pair[0] < pair[1]);
        }
    }

    #[test]
    fn test_stylometry_differentiates_cozy_from_dark_action() {
        let cozy_html = vec![r#"<p>Sunlight warmed the quiet kitchen as she poured two cups of gentle tea.
            "Would you like a blanket?" she smiled softly, offering a warm hug and cheerful laughter.
            He chuckled fondly in the peaceful, cozy comfort of home, relieved and happy.</p>"#
            .to_string()];

        let dark_action_html = vec![r#"<p>Blood soaked the shattered alley! Suddenly he ran!
            A blade struck the shadows. Panic raced through his pulse!
            Screams echoed through the cold darkness, trapped in deadly terror and desperate grief.
            The assassin lunged again—no escape, only fire, smoke, and sharp wounds!</p>"#
            .to_string()];

        let cozy = analyze_prose(&cozy_html);
        let dark = analyze_prose(&dark_action_html);

        assert!(
            cozy.emotional_valence > dark.emotional_valence + 0.5,
            "cozy valence {} should be much higher than dark {}",
            cozy.emotional_valence,
            dark.emotional_valence
        );
        assert!(
            dark.tension_score > cozy.tension_score + 0.3,
            "dark tension {} should be much higher than cozy {}",
            dark.tension_score,
            cozy.tension_score
        );
        assert!(
            cozy.dialogue_ratio > dark.dialogue_ratio,
            "cozy dialogue {} should exceed pure narration {}",
            cozy.dialogue_ratio,
            dark.dialogue_ratio
        );
        assert_eq!(cozy.pov_style, "third");
    }

    #[test]
    fn test_first_person_pov_detection() {
        let first_person_html = vec![
            r#"<p>I walked down my street alone. I told myself I would survive, and my heart kept steady.
            I checked my coat and reminded myself that I had no choice.</p>"#
                .to_string(),
        ];
        let profile = analyze_prose(&first_person_html);
        assert_eq!(profile.pov_style, "first");
    }

    #[test]
    fn test_weighted_mean_pool_and_pgvector_format() {
        let pooled = weighted_mean_pool_l2_normalize(&[
            (vec![1.0, 0.0, 0.0], 2.0),
            (vec![0.0, 1.0, 0.0], 1.0),
        ])
        .expect("should pool");

        let norm: f32 = pooled.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5);
        assert!(pooled[0] > pooled[1]);
        let formatted = format_pgvector(&pooled);
        assert!(formatted.starts_with('[') && formatted.ends_with(']'));
    }

    #[test]
    fn test_build_embedding_chunks_with_e5_prefix() {
        let chapters: Vec<String> = (1..=30)
            .map(|i| format!("<p>Chapter {} has enough prose words to form a valid chunk across a long epic story with characters exploring worlds and emotions deeply together.</p>", i))
            .collect();

        let chunks = build_embedding_chunks(
            "Epic Saga",
            "A sweeping saga across galaxies.",
            &["Star Wars".to_string()],
            &["Slow Burn".to_string()],
            &["emotional".to_string()],
            &chapters,
            11,
            true,
        );

        // 1 metadata chunk + 11 stratified chapter chunks = 12 bounded chunks
        assert_eq!(chunks.len(), 12);
        assert!(chunks[0].0.starts_with("passage: Title: Epic Saga"));
        assert_eq!(chunks[0].1, 2.0);
        assert!(chunks[1].0.starts_with("passage: Chapter 1"));
        assert!(chunks[11].0.starts_with("passage: Chapter 30"));
    }
}
