use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub const DEFAULT_NUM_HASHES: usize = 64;

/// Generates word n-grams (shingles) from sanitized text.
pub fn generate_shingles(text: &str, n: usize) -> HashSet<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() < n {
        let mut set = HashSet::new();
        set.insert(text.to_lowercase());
        return set;
    }

    let mut shingles = HashSet::with_capacity(words.len() - n + 1);
    for window in words.windows(n) {
        shingles.insert(window.join(" ").to_lowercase());
    }
    shingles
}

/// Generates a MinHash signature (vector of u64 hash values) from a set of shingles.
pub fn compute_minhash_signature(text: &str, num_hashes: usize) -> Vec<u64> {
    let shingles = generate_shingles(text, 5);
    if shingles.is_empty() {
        return vec![0; num_hashes];
    }

    let mut signature = vec![u64::MAX; num_hashes];

    for shingle in &shingles {
        for (i, hash_slot) in signature.iter_mut().enumerate().take(num_hashes) {
            let mut hasher = Sha256::new();
            hasher.update(shingle.as_bytes());
            hasher.update((i as u64).to_le_bytes());
            let hash_bytes = hasher.finalize();

            // Extract first 8 bytes as u64
            let mut buf = [0u8; 8];
            buf.copy_from_slice(&hash_bytes[0..8]);
            let hash_val = u64::from_le_bytes(buf);
            if hash_val < *hash_slot {
                *hash_slot = hash_val;
            }
        }
    }

    signature
}

/// Serializes a MinHash signature vector into a compact hex string.
pub fn serialize_signature(signature: &[u64]) -> String {
    signature
        .iter()
        .map(|val| format!("{:016x}", val))
        .collect::<Vec<String>>()
        .join(",")
}

/// Deserializes a hex string back into a MinHash signature vector.
pub fn deserialize_signature(serialized: &str) -> Vec<u64> {
    serialized
        .split(',')
        .filter_map(|s| u64::from_str_radix(s.trim(), 16).ok())
        .collect()
}

/// Estimates Jaccard similarity between two MinHash signatures (0.0 to 1.0).
pub fn estimate_similarity(sig_a: &[u64], sig_b: &[u64]) -> f32 {
    if sig_a.is_empty() || sig_b.is_empty() || sig_a.len() != sig_b.len() {
        return 0.0;
    }

    let mut matches = 0;
    for (a, b) in sig_a.iter().zip(sig_b.iter()) {
        if a == b {
            matches += 1;
        }
    }

    matches as f32 / sig_a.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_identical_text_similarity() {
        let text1 = "The hero walked across the vast desert dunes beneath the twin blazing suns.";
        let text2 = "The hero walked across the vast desert dunes beneath the twin blazing suns.";

        let sig1 = compute_minhash_signature(text1, DEFAULT_NUM_HASHES);
        let sig2 = compute_minhash_signature(text2, DEFAULT_NUM_HASHES);

        let similarity = estimate_similarity(&sig1, &sig2);
        assert!((similarity - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn test_different_text_low_similarity() {
        let text1 =
            "Quantum physics explores atomic scale interactions and probability amplitudes.";
        let text2 = "A fantasy wizard brewed an elderberry potion inside the ancient hollow tree.";

        let sig1 = compute_minhash_signature(text1, DEFAULT_NUM_HASHES);
        let sig2 = compute_minhash_signature(text2, DEFAULT_NUM_HASHES);

        let similarity = estimate_similarity(&sig1, &sig2);
        assert!(similarity < 0.20);
    }

    #[test]
    fn test_signature_serialization_roundtrip() {
        let text = "Sample fanfiction chapter text for testing serialization of signatures.";
        let sig = compute_minhash_signature(text, 16);
        let serialized = serialize_signature(&sig);
        let deserialized = deserialize_signature(&serialized);

        assert_eq!(sig, deserialized);
    }
}
