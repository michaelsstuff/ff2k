use axum::{async_trait, extract::FromRequestParts, http::request::Parts};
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    #[tokio::test]
    async fn test_edge_geo_cloudflare_headers() {
        let req = Request::builder()
            .header("cf-ipcountry", "de")
            .header("cf-connecting-ip", "198.51.100.42")
            .body(())
            .unwrap();
        let (mut parts, _) = req.into_parts();

        let geo = EdgeGeo::from_request_parts(&mut parts, &()).await.unwrap();
        assert_eq!(geo.country_code, "DE");
        assert_eq!(geo.client_ip, Some("198.51.100.42".to_string()));
    }

    #[tokio::test]
    async fn test_edge_geo_fallback_x_forwarded_for() {
        let req = Request::builder()
            .header(
                "x-forwarded-for",
                "203.0.113.195, 70.41.3.18, 150.172.238.178",
            )
            .body(())
            .unwrap();
        let (mut parts, _) = req.into_parts();

        let geo = EdgeGeo::from_request_parts(&mut parts, &()).await.unwrap();
        assert_eq!(geo.country_code, "US");
        assert_eq!(geo.client_ip, Some("203.0.113.195".to_string()));
    }

    #[tokio::test]
    async fn test_edge_geo_default_values() {
        let req = Request::builder().body(()).unwrap();
        let (mut parts, _) = req.into_parts();

        let geo = EdgeGeo::from_request_parts(&mut parts, &()).await.unwrap();
        assert_eq!(geo.country_code, "US");
        assert_eq!(geo.client_ip, None);
    }
}
