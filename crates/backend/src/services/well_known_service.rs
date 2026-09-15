use serde_json::{json, Value};
use shared::{AppError, AppResult};

pub const PGP_PUBLIC_KEY: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEaplP2BYJKwYBBAHaRw8BAQdAKT6TulKfhvgJ5rBfCWFI5eEVYtDe5HoM
RWMNZPqMmPPNJXNlY3VyaXR5QGZmMmsubmV0IDxzZWN1cml0eUBmZjJrLm5l
dD7CwBEEExYKAIMFgmqZT9gDCwkHCRDI0P+CvFioBEUUAAAAAAAcACBzYWx0
QG5vdGF0aW9ucy5vcGVucGdwanMub3Jn2ebq6N4hW6siRhp052/rOIbSSpHn
6uquaiq20LM9RroDFQoIBBYAAgECGQECmwMCHgEWIQQpepSriqgZcXS7K+7I
0P+CvFioBAAApbUBAJBl9GhNQyVotNe0PqW22hbr7VjVzcTcCGQdvzJYwD3s
AQDT6nNLyLtboUf2kl7kq349MFWuj9Ha0FES91jIFLDwDs44BGqZT9gSCisG
AQQBl1UBBQEBB0BHkYUYeWnkORCT+5qMiD/F3N1pNXzeS7mkv8fl6eD0EQMB
CAfCvgQYFgoAcAWCaplP2AkQyND/grxYqARFFAAAAAAAHAAgc2FsdEBub3Rh
dGlvbnMub3BlbnBncGpzLm9yZyIpytW6Ol8MVH8ieOCc7s4vamCf7BF6sYIr
y9WkaMPtApsMFiEEKXqUq4qoGXF0uyvuyND/grxYqAQAAEUDAQDmd2ZAM2U+
c/qSbUYN/PJD+71s1Ol/Tb/FIs1vTqiXVwD9HF17IZbF3buEVwm13hEPDvRj
X1iVqhPStxxgUQsbbQM=
=dTGC
-----END PGP PUBLIC KEY BLOCK-----
"#;

pub fn get_security_txt(base_url: &str) -> AppResult<String> {
    let clean_base = base_url.trim_end_matches('/');
    let body = format!(
        "Contact: mailto:security@ff2k.net\n\
        Expires: 2027-12-31T23:59:59.000Z\n\
        Encryption: {clean_base}/.well-known/pgp-key.txt\n\
        Preferred-Languages: en\n\
        Canonical: {clean_base}/.well-known/security.txt\n\
        Policy: {clean_base}/legal/privacy\n"
    );
    Ok(body)
}

pub fn get_pgp_key() -> AppResult<&'static str> {
    Ok(PGP_PUBLIC_KEY)
}

pub fn get_apple_app_site_association() -> AppResult<Value> {
    Ok(json!({
        "applinks": {
            "apps": [],
            "details": [
                {
                    "appID": "TEAMID.net.ff2k.app",
                    "paths": [
                        "/works/*",
                        "/fandoms/*",
                        "/users/*"
                    ]
                }
            ]
        },
        "webcredentials": {
            "apps": ["TEAMID.net.ff2k.app"]
        }
    }))
}

pub fn get_assetlinks() -> AppResult<Value> {
    Ok(json!([
        {
            "relation": ["delegate_permission/common.handle_all_urls"],
            "target": {
                "namespace": "android_app",
                "package_name": "net.ff2k.app",
                "sha256_cert_fingerprints": [
                    "00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00:00"
                ]
            }
        }
    ]))
}

pub fn get_traffic_advice() -> AppResult<Value> {
    Ok(json!([
        {
            "user_agent": "prefetch-proxy",
            "google_prefetch_proxy_eap": {
                "fraction": 1.0
            }
        }
    ]))
}

pub fn get_openid_configuration(base_url: &str) -> AppResult<Value> {
    let clean_base = base_url.trim_end_matches('/');
    Ok(json!({
        "issuer": clean_base,
        "authorization_endpoint": format!("{clean_base}/api/v1/auth/authorize"),
        "token_endpoint": format!("{clean_base}/api/v1/auth/token"),
        "userinfo_endpoint": format!("{clean_base}/api/v1/auth/userinfo"),
        "jwks_uri": format!("{clean_base}/.well-known/jwks.json"),
        "response_types_supported": ["code", "token"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256", "EdDSA"]
    }))
}

pub fn get_jwks() -> AppResult<Value> {
    Ok(json!({
        "keys": []
    }))
}

pub fn get_webfinger(resource: Option<&str>, base_url: &str) -> AppResult<Value> {
    let clean_base = base_url.trim_end_matches('/');
    let res = resource.ok_or_else(|| {
        AppError::BadRequest("Missing 'resource' query parameter for webfinger".to_string())
    })?;

    if res.trim().is_empty() {
        return Err(AppError::BadRequest(
            "Query parameter 'resource' cannot be empty".to_string(),
        ));
    }

    let username = if let Some(acct) = res.strip_prefix("acct:") {
        acct.split('@').next().unwrap_or(acct)
    } else {
        res.trim_start_matches('/')
    };

    Ok(json!({
        "subject": res,
        "aliases": [
            format!("{clean_base}/users/{username}")
        ],
        "links": [
            {
                "rel": "http://webfinger.net/rel/profile-page",
                "type": "text/html",
                "href": format!("{clean_base}/users/{username}")
            }
        ]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_security_txt_generation() {
        let txt = get_security_txt("https://ff2k.net").unwrap();
        assert!(txt.contains("Contact: mailto:security@ff2k.net"));
        assert!(txt.contains("Expires: 2027-12-31T23:59:59.000Z"));
        assert!(txt.contains("Encryption: https://ff2k.net/.well-known/pgp-key.txt"));
        assert!(txt.contains("Canonical: https://ff2k.net/.well-known/security.txt"));
        assert!(txt.contains("Policy: https://ff2k.net/legal/privacy"));
    }

    #[test]
    fn test_pgp_key() {
        let key = get_pgp_key().unwrap();
        assert!(key.contains("BEGIN PGP PUBLIC KEY BLOCK"));
        assert!(key.contains("END PGP PUBLIC KEY BLOCK"));
    }

    #[test]
    fn test_apple_app_site_association() {
        let val = get_apple_app_site_association().unwrap();
        assert!(val.get("applinks").is_some());
        assert!(val.get("webcredentials").is_some());
    }

    #[test]
    fn test_assetlinks() {
        let val = get_assetlinks().unwrap();
        let arr = val.as_array().expect("must be array");
        assert!(!arr.is_empty());
        assert_eq!(arr[0]["target"]["package_name"], "net.ff2k.app");
    }

    #[test]
    fn test_traffic_advice() {
        let val = get_traffic_advice().unwrap();
        let arr = val.as_array().expect("must be array");
        assert_eq!(arr[0]["user_agent"], "prefetch-proxy");
    }

    #[test]
    fn test_openid_configuration() {
        let val = get_openid_configuration("https://ff2k.net").unwrap();
        assert_eq!(val["issuer"], "https://ff2k.net");
        assert_eq!(val["jwks_uri"], "https://ff2k.net/.well-known/jwks.json");
    }

    #[test]
    fn test_jwks() {
        let val = get_jwks().unwrap();
        assert!(val["keys"].is_array());
    }

    #[test]
    fn test_webfinger() {
        let err = get_webfinger(None, "https://ff2k.net").unwrap_err();
        match err {
            AppError::BadRequest(_) => {}
            _ => panic!("Expected BadRequest on missing resource"),
        }

        let val = get_webfinger(Some("acct:alice@ff2k.net"), "https://ff2k.net").unwrap();
        assert_eq!(val["subject"], "acct:alice@ff2k.net");
        assert_eq!(val["links"][0]["href"], "https://ff2k.net/users/alice");
    }
}
