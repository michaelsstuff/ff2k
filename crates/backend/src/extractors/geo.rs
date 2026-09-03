use axum::{
    async_trait,
    extract::FromRequestParts,
    http::request::Parts,
};
use shared::AppError;

#[derive(Debug, Clone)]
pub struct EdgeGeo {
    pub country_code: String,
    #[allow(dead_code)]
    pub client_ip: Option<String>,
}


#[async_trait]
impl<S> FromRequestParts<S> for EdgeGeo
where
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        // Cloudflare injects CF-IPCountry header
        let country_code = parts
            .headers
            .get("cf-ipcountry")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_uppercase())
            .unwrap_or_else(|| "US".to_string());

        let client_ip = parts
            .headers
            .get("cf-connecting-ip")
            .or_else(|| parts.headers.get("x-forwarded-for"))
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(',').next().unwrap_or("").trim().to_string());

        Ok(Self {
            country_code,
            client_ip,
        })
    }
}

