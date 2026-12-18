use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Generates a Peppered HMAC-SHA256 hash for GDPR-compliant cryptographic ban lists.
/// Normalizes strings (e.g. trimming and lowercasing emails or provider sub IDs).
pub fn hash_identity_peppered(identifier: &str, pepper: &str) -> String {
    let normalized = identifier.trim().to_lowercase();
    let mut mac =
        HmacSha256::new_from_slice(pepper.as_bytes()).expect("HMAC can take key of any size");
    mac.update(normalized.as_bytes());
    let result = mac.finalize();
    hex::encode(result.into_bytes())
}

/// Generates a per-work unlinkable cryptographic nullifier for anonymous reader vibe voting.
///
/// Stored ONLY in `work_vibe_receipts(work_id, voter_nullifier_hash)` with no `user_id`,
/// no chosen mood key, and no timestamp — enforcing 1 unique vote per reader per work
/// without allowing reconstruction of who voted for which mood.
pub fn compute_vibe_vote_nullifier(
    work_id: &uuid::Uuid,
    user_id: &uuid::Uuid,
    pepper: &str,
) -> String {
    let payload = format!("vibe_vote:{}:{}", work_id, user_id);
    let mut mac =
        HmacSha256::new_from_slice(pepper.as_bytes()).expect("HMAC can take key of any size");
    mac.update(payload.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Generates an Argon2id password hash with a secure random salt.
pub fn hash_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    let password_hash = argon2.hash_password(password.as_bytes(), &salt)?;
    Ok(password_hash.to_string())
}

/// Verifies a password against an Argon2id hash.
pub fn verify_password(password: &str, password_hash: &str) -> bool {
    let parsed_hash = match PasswordHash::new(password_hash) {
        Ok(h) => h,
        Err(_) => return false,
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed_hash)
        .is_ok()
}

/// Computes a standard FIPS 180-4 SHA-1 digest returning a 40-character uppercase hexadecimal string.
/// Self-contained to avoid extra workspace dependencies and Hakari regeneration.
pub fn sha1_hex_upper(data: &[u8]) -> String {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);

    // Pre-processing: padding with 0x80 then zeros until len % 64 == 56
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0x00);
    }
    // Append 64-bit big-endian length
    msg.extend_from_slice(&bit_len.to_be_bytes());

    // Process each 512-bit (64-byte) chunk
    let (chunks, _) = msg.as_chunks::<64>();
    for chunk in chunks {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let mut a = h0;
        let mut b = h1;
        let mut c = h2;
        let mut d = h3;
        let mut e = h4;

        for (i, &w_val) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };

            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(w_val);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    format!("{:08X}{:08X}{:08X}{:08X}{:08X}", h0, h1, h2, h3, h4)
}

/// Splits a password into its HaveIBeenPwned k-anonymity 5-character prefix and 35-character suffix.
pub fn hibp_k_anonymity_split(password: &str) -> (String, String) {
    let hash = sha1_hex_upper(password.as_bytes());
    let prefix = hash[0..5].to_string();
    let suffix = hash[5..40].to_string();
    (prefix, suffix)
}

/// Generates a secure random hex token (e.g., for API keys or sessions).
pub fn generate_secure_token(byte_len: usize) -> String {
    let mut bytes = vec![0u8; byte_len];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Generates an HMAC-SHA256 signature for Age-Verification tokens on Clean URL edge caching.
pub fn sign_age_token(user_id: &str, is_adult: bool, secret: &str) -> String {
    let payload = format!("{}:{}", user_id, if is_adult { "18+" } else { "under18" });
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC can take key of any size");
    mac.update(payload.as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    format!("{}.{}", payload, sig)
}

/// Verifies HMAC-SHA256 signature for Age-Verification tokens.
pub fn verify_age_token(token: &str, secret: &str) -> Option<(String, bool)> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 2 {
        return None;
    }
    let payload = parts[0];
    let signature = parts[1];

    let provided_sig = hex::decode(signature).ok()?;
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(payload.as_bytes());
    if mac.verify_slice(&provided_sig).is_err() {
        return None;
    }

    let payload_parts: Vec<&str> = payload.split(':').collect();
    if payload_parts.len() != 2 {
        return None;
    }

    let user_id = payload_parts[0].to_string();
    let is_adult = payload_parts[1] == "18+";
    Some((user_id, is_adult))
}

/// Masks an IP address to the subnet level (/24 for IPv4, /64 for IPv6).
pub fn mask_ip_to_subnet(ip_str: &str) -> String {
    let clean = ip_str.trim();
    // Try parsing directly (works for IPv6 and IPv4 without port)
    // If it has port like 1.2.3.4:5678, strip the port
    let parse_target = if clean.contains('.') && clean.contains(':') {
        clean.split(':').next().unwrap_or(clean)
    } else {
        clean
    };

    if let Ok(ip) = parse_target.parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => {
                let octets = v4.octets();
                format!("{}.{}.{}.0/24", octets[0], octets[1], octets[2])
            }
            std::net::IpAddr::V6(v6) => {
                let segments = v6.segments();
                format!(
                    "{:x}:{:x}:{:x}:{:x}::/64",
                    segments[0], segments[1], segments[2], segments[3]
                )
            }
        }
    } else {
        "127.0.0.0/24".to_string()
    }
}

/// Generates a short-lived (10-minute) HMAC-signed ephemeral token bound to a specific story.
pub fn sign_ephemeral_like_token(work_id: &uuid::Uuid, secret: &str) -> String {
    let timestamp = chrono::Utc::now().timestamp();
    let payload = format!("{}:{}", work_id, timestamp);

    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC can take key of any size");
    mac.update(payload.as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());

    format!("{}.{}", payload, sig)
}

/// Verifies a short-lived ephemeral like token (checks signature, work binding, and 10-minute expiry).
pub fn verify_ephemeral_like_token(
    token: &str,
    expected_work_id: &uuid::Uuid,
    secret: &str,
) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 2 {
        return false;
    }
    let payload = parts[0];
    let signature = parts[1];

    let provided_sig = match hex::decode(signature) {
        Ok(b) => b,
        Err(_) => return false,
    };
    let mut mac = match HmacSha256::new_from_slice(secret.as_bytes()) {
        Ok(m) => m,
        Err(_) => return false,
    };
    mac.update(payload.as_bytes());
    if mac.verify_slice(&provided_sig).is_err() {
        return false;
    }

    let payload_parts: Vec<&str> = payload.split(':').collect();
    if payload_parts.len() != 2 {
        return false;
    }

    let token_work_id = match uuid::Uuid::parse_str(payload_parts[0]) {
        Ok(id) => id,
        Err(_) => return false,
    };

    if token_work_id != *expected_work_id {
        return false;
    }

    let token_timestamp = match payload_parts[1].parse::<i64>() {
        Ok(ts) => ts,
        Err(_) => return false,
    };

    let now = chrono::Utc::now().timestamp();
    // Valid for 10 minutes (600 seconds)
    token_timestamp <= now + 5 && now - token_timestamp <= 600
}

/// Generates an HMAC-signed ephemeral engagement token bound to a work, IP subnet, and timestamp.
pub fn sign_engagement_token(work_id: &uuid::Uuid, subnet: &str, secret: &str) -> String {
    sign_engagement_token_with_timestamp(work_id, subnet, secret, chrono::Utc::now().timestamp())
}

/// Generates an engagement token with an explicit timestamp (useful for tests or delayed loading).
pub fn sign_engagement_token_with_timestamp(
    work_id: &uuid::Uuid,
    subnet: &str,
    secret: &str,
    timestamp: i64,
) -> String {
    let payload = format!("{}:{}:{}", work_id, subnet, timestamp);

    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC can take key of any size");
    mac.update(payload.as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());

    format!("{}.{}", payload, sig)
}

/// Verifies a subnet-bound engagement token.
/// Requires the token to be at least 5 seconds old (Proof of Engagement) and at most 1 hour (3600 seconds) old.
pub fn verify_engagement_token(
    token: &str,
    expected_work_id: &uuid::Uuid,
    expected_subnet: &str,
    secret: &str,
) -> bool {
    let (payload, signature) = match token.rsplit_once('.') {
        Some(p) => p,
        None => return false,
    };

    let provided_sig = match hex::decode(signature) {
        Ok(b) => b,
        Err(_) => return false,
    };
    let mut mac = match HmacSha256::new_from_slice(secret.as_bytes()) {
        Ok(m) => m,
        Err(_) => return false,
    };
    mac.update(payload.as_bytes());
    if mac.verify_slice(&provided_sig).is_err() {
        return false;
    }

    // Payload format: <work_id>:<subnet>:<timestamp>
    let (token_work_id_str, rest) = match payload.split_once(':') {
        Some(r) => r,
        None => return false,
    };

    let (token_subnet, token_timestamp_str) = match rest.rsplit_once(':') {
        Some(r) => r,
        None => return false,
    };

    let token_work_id = match uuid::Uuid::parse_str(token_work_id_str) {
        Ok(id) => id,
        Err(_) => return false,
    };

    if token_work_id != *expected_work_id {
        return false;
    }

    if token_subnet != expected_subnet {
        return false;
    }

    let token_timestamp = match token_timestamp_str.parse::<i64>() {
        Ok(ts) => ts,
        Err(_) => return false,
    };

    let now = chrono::Utc::now().timestamp();
    // Enforce >= 5 seconds reading time and <= 3600 seconds (1 hour) validity.
    now >= token_timestamp + 5 && now - token_timestamp <= 3600
}

/// Computes an HMAC-SHA256 hex signature over a raw webhook payload (e.g., Zammad / FreeScout).
pub fn sign_webhook_payload(payload: &[u8], secret: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC can take key of any size");
    mac.update(payload);
    hex::encode(mac.finalize().into_bytes())
}

/// Verifies an HMAC-SHA256 webhook signature in constant time.
/// Accepts either raw 64-character hex or `sha256=<hex>` header formats.
pub fn verify_webhook_signature(payload: &[u8], signature_header: &str, secret: &str) -> bool {
    use subtle::ConstantTimeEq;

    let clean_sig = signature_header
        .trim()
        .strip_prefix("sha256=")
        .or_else(|| signature_header.trim().strip_prefix("SHA256="))
        .unwrap_or_else(|| signature_header.trim());

    let provided_bytes = match hex::decode(clean_sig) {
        Ok(b) if b.len() == 32 => b,
        _ => return false,
    };

    let mut mac = match HmacSha256::new_from_slice(secret.as_bytes()) {
        Ok(m) => m,
        Err(_) => return false,
    };
    mac.update(payload);
    let expected_bytes = mac.finalize().into_bytes();

    expected_bytes.as_slice().ct_eq(&provided_bytes).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_subnet_masking() {
        assert_eq!(mask_ip_to_subnet("198.51.100.42"), "198.51.100.0/24");
        assert_eq!(mask_ip_to_subnet("192.168.1.254:8080"), "192.168.1.0/24");
        assert_eq!(
            mask_ip_to_subnet("2001:0db8:85a3:0000:0000:8a2e:0370:7334"),
            "2001:db8:85a3:0::/64"
        );
    }

    #[test]
    fn test_ephemeral_token_lifecycle() {
        let secret = "like_token_secret_test";
        let work_id = uuid::Uuid::new_v4();
        let other_work_id = uuid::Uuid::new_v4();

        let token = sign_ephemeral_like_token(&work_id, secret);
        assert!(verify_ephemeral_like_token(&token, &work_id, secret));
        assert!(!verify_ephemeral_like_token(&token, &other_work_id, secret));
        assert!(!verify_ephemeral_like_token(
            &token,
            &work_id,
            "wrong_secret"
        ));
    }

    #[test]
    fn test_engagement_token_lifecycle() {
        let secret = "engagement_secret_test";
        let work_id = uuid::Uuid::new_v4();
        let other_work_id = uuid::Uuid::new_v4();
        let subnet = "198.51.100.0/24";
        let other_subnet = "203.0.113.0/24";
        let now = chrono::Utc::now().timestamp();

        // 1. Valid token generated 10 seconds ago
        let valid_token = sign_engagement_token_with_timestamp(&work_id, subnet, secret, now - 10);
        assert!(verify_engagement_token(
            &valid_token,
            &work_id,
            subnet,
            secret
        ));

        // 2. Mismatched work_id
        assert!(!verify_engagement_token(
            &valid_token,
            &other_work_id,
            subnet,
            secret
        ));

        // 3. Mismatched subnet
        assert!(!verify_engagement_token(
            &valid_token,
            &work_id,
            other_subnet,
            secret
        ));

        // 4. Invalid secret
        assert!(!verify_engagement_token(
            &valid_token,
            &work_id,
            subnet,
            "wrong_secret"
        ));

        // 5. Too fresh (generated right now, < 5s reading time elapsed)
        let fresh_token = sign_engagement_token_with_timestamp(&work_id, subnet, secret, now);
        assert!(!verify_engagement_token(
            &fresh_token,
            &work_id,
            subnet,
            secret
        ));

        // 6. Expired (> 3600 seconds)
        let expired_token =
            sign_engagement_token_with_timestamp(&work_id, subnet, secret, now - 3601);
        assert!(!verify_engagement_token(
            &expired_token,
            &work_id,
            subnet,
            secret
        ));

        // 7. IPv6 subnet with multiple colons
        let ipv6_subnet = "2001:db8:85a3:0::/64";
        let ipv6_token =
            sign_engagement_token_with_timestamp(&work_id, ipv6_subnet, secret, now - 10);
        assert!(verify_engagement_token(
            &ipv6_token,
            &work_id,
            ipv6_subnet,
            secret
        ));
    }

    #[test]
    fn test_peppered_ban_hashing() {
        let pepper = "super_secret_test_pepper";
        let email1 = "User@Example.COM";
        let email2 = "user@example.com";
        let hash1 = hash_identity_peppered(email1, pepper);
        let hash2 = hash_identity_peppered(email2, pepper);

        assert_eq!(hash1, hash2);
        assert_eq!(hash1.len(), 64);
    }

    #[test]
    fn test_password_hashing() {
        let password = "SuperSecretPassword123!";
        let hash = hash_password(password).expect("Hash password failed");
        assert!(verify_password(password, &hash));
        assert!(!verify_password("WrongPassword", &hash));
    }

    #[test]
    fn test_age_token_verification() {
        let secret = "edge_secret_test";
        let token = sign_age_token("user-123", true, secret);
        let verified = verify_age_token(&token, secret);
        assert_eq!(verified, Some(("user-123".to_string(), true)));

        let invalid = verify_age_token(&token, "wrong_secret");
        assert!(invalid.is_none());
    }

    #[test]
    fn test_sha1_and_hibp_split() {
        // NIST test vector: "" (empty string)
        assert_eq!(
            sha1_hex_upper(b""),
            "DA39A3EE5E6B4B0D3255BFEF95601890AFD80709"
        );

        // NIST test vector: "abc"
        assert_eq!(
            sha1_hex_upper(b"abc"),
            "A9993E364706816ABA3E25717850C26C9CD0D89D"
        );

        // Known password hash for "password"
        assert_eq!(
            sha1_hex_upper(b"password"),
            "5BAA61E4C9B93F3F0682250B6CF8331B7EE68FD8"
        );

        // HIBP k-anonymity prefix (5) and suffix (35) split
        let (prefix, suffix) = hibp_k_anonymity_split("password");
        assert_eq!(prefix, "5BAA6");
        assert_eq!(suffix, "1E4C9B93F3F0682250B6CF8331B7EE68FD8");
        assert_eq!(
            format!("{}{}", prefix, suffix),
            "5BAA61E4C9B93F3F0682250B6CF8331B7EE68FD8"
        );
    }

    #[test]
    fn test_webhook_hmac_signature_verification() {
        let secret = "helpdesk_webhook_hmac_secret";
        let payload =
            br#"{"report_id":"123","agent_email":"mod@ff2k.local","action":"dismiss_report"}"#;

        let sig = sign_webhook_payload(payload, secret);
        assert_eq!(sig.len(), 64);

        // Raw hex
        assert!(verify_webhook_signature(payload, &sig, secret));
        // sha256= prefixed hex (Zammad / GitHub style)
        assert!(verify_webhook_signature(
            payload,
            &format!("sha256={}", sig),
            secret
        ));
        // Invalid secret or modified payload fails
        assert!(!verify_webhook_signature(payload, &sig, "wrong_secret"));
        assert!(!verify_webhook_signature(b"tampered", &sig, secret));
        assert!(!verify_webhook_signature(payload, "not_hex", secret));
    }

    #[test]
    fn test_vibe_vote_nullifier_deterministic_and_unlinkable() {
        let work_a = uuid::Uuid::new_v4();
        let work_b = uuid::Uuid::new_v4();
        let user_1 = uuid::Uuid::new_v4();
        let user_2 = uuid::Uuid::new_v4();
        let pepper = "test_vibe_pepper";

        let n1 = compute_vibe_vote_nullifier(&work_a, &user_1, pepper);
        let n1_repeat = compute_vibe_vote_nullifier(&work_a, &user_1, pepper);
        let n_other_work = compute_vibe_vote_nullifier(&work_b, &user_1, pepper);
        let n_other_user = compute_vibe_vote_nullifier(&work_a, &user_2, pepper);
        let n_other_pepper = compute_vibe_vote_nullifier(&work_a, &user_1, "different_pepper");

        assert_eq!(n1.len(), 64);
        assert_eq!(n1, n1_repeat);
        assert_ne!(n1, n_other_work);
        assert_ne!(n1, n_other_user);
        assert_ne!(n1, n_other_pepper);
    }
}
