use crate::error::AdminError;
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Deserializer, Serialize};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::RwLock;

const CACHE_TTL: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CfClaims {
    #[serde(deserialize_with = "deserialize_aud")]
    pub aud: Vec<String>,
    pub email: String,
    pub sub: String,
    pub iss: String,
    pub exp: usize,
    pub iat: Option<usize>,
    pub identity_nonce: Option<String>,
}

fn deserialize_aud<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    struct AudVisitor;

    impl<'de> serde::de::Visitor<'de> for AudVisitor {
        type Value = Vec<String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            formatter.write_str("a string or an array of strings")
        }

        fn visit_str<E>(self, v: &str) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(vec![v.to_string()])
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: serde::de::SeqAccess<'de>,
        {
            let mut vec = Vec::new();
            while let Some(elem) = seq.next_element()? {
                vec.push(elem);
            }
            Ok(vec)
        }
    }

    deserializer.deserialize_any(AudVisitor)
}

#[derive(Clone)]
pub struct JwksCache {
    client: reqwest::Client,
    certs_url: String,
    cached: Arc<RwLock<Option<(JwkSet, Instant)>>>,
}

impl JwksCache {
    pub fn new(team_domain: &str) -> Self {
        let clean_domain = team_domain.trim_end_matches('/');
        let certs_url =
            if clean_domain.starts_with("http://") || clean_domain.starts_with("https://") {
                format!("{}/cdn-cgi/access/certs", clean_domain)
            } else {
                format!(
                    "https://{}.cloudflareaccess.com/cdn-cgi/access/certs",
                    clean_domain
                )
            };

        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
            certs_url,
            cached: Arc::new(RwLock::new(None)),
        }
    }

    pub fn certs_url(&self) -> &str {
        &self.certs_url
    }

    pub async fn get_decoding_key(&self, kid: &str) -> Result<DecodingKey, AdminError> {
        // Fast path: check current cached JWKS
        {
            let read = self.cached.read().await;
            if let Some((ref jwks, timestamp)) = *read {
                if timestamp.elapsed() < CACHE_TTL {
                    if let Some(jwk) = jwks.find(kid) {
                        return DecodingKey::from_jwk(jwk).map_err(AdminError::from);
                    }
                }
            }
        }

        // Slow path: fetch or refresh JWKS from Cloudflare
        let mut write = self.cached.write().await;
        // Double-check write lock in case another task refreshed it
        if let Some((ref jwks, timestamp)) = *write {
            if timestamp.elapsed() < CACHE_TTL {
                if let Some(jwk) = jwks.find(kid) {
                    return DecodingKey::from_jwk(jwk).map_err(AdminError::from);
                }
            }
        }

        tracing::info!(
            "Fetching Cloudflare Access JWKS public certs from {}",
            self.certs_url
        );
        let resp = self
            .client
            .get(&self.certs_url)
            .send()
            .await
            .map_err(|e| AdminError::InternalServerError(format!("JWKS fetch error: {}", e)))?;

        if !resp.status().is_success() {
            return Err(AdminError::InternalServerError(format!(
                "JWKS endpoint returned status {}",
                resp.status()
            )));
        }

        let jwks: JwkSet = resp.json().await.map_err(|e| {
            AdminError::InternalServerError(format!("Failed to parse JWKS JSON: {}", e))
        })?;

        let decoding_key = jwks
            .find(kid)
            .map(|jwk| DecodingKey::from_jwk(jwk).map_err(AdminError::from))
            .ok_or_else(|| {
                AdminError::Unauthorized(format!(
                    "Key ID '{}' not found in Cloudflare Access JWKS",
                    kid
                ))
            })??;

        *write = Some((jwks, Instant::now()));
        Ok(decoding_key)
    }

    pub async fn verify_token(
        &self,
        token: &str,
        expected_aud: &str,
    ) -> Result<CfClaims, AdminError> {
        let header = decode_header(token).map_err(AdminError::from)?;
        if header.alg != Algorithm::RS256 {
            return Err(AdminError::Unauthorized(format!(
                "Unsupported JWT algorithm: {:?}",
                header.alg
            )));
        }

        let kid = header.kid.ok_or_else(|| {
            AdminError::Unauthorized("Missing kid (Key ID) header in JWT".to_string())
        })?;

        let key = self.get_decoding_key(&kid).await?;

        let mut validation = Validation::new(Algorithm::RS256);
        if !expected_aud.is_empty() {
            validation.set_audience(&[expected_aud]);
        } else {
            validation.validate_aud = false;
        }

        let token_data = decode::<CfClaims>(token, &key, &validation).map_err(AdminError::from)?;

        if !expected_aud.is_empty() && !token_data.claims.aud.iter().any(|a| a == expected_aud) {
            return Err(AdminError::Unauthorized(format!(
                "Audience mismatch: expected '{}', found {:?}",
                expected_aud, token_data.claims.aud
            )));
        }

        Ok(token_data.claims)
    }
}
