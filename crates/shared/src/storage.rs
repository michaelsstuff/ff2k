use crate::{config::AppConfig, AppError, AppResult};
use aws_config::BehaviorVersion;
use aws_sdk_s3::{
    config::{Credentials, Region},
    presigning::PresigningConfig,
    primitives::ByteStream,
    Client,
};
use std::time::Duration;
use uuid::Uuid;

#[derive(Clone)]
pub struct BlobStorageClient {
    client: Client,
    presign_client: Client,
    bucket: String,
}

impl BlobStorageClient {
    pub async fn new(config: &AppConfig) -> Self {
        let credentials = Credentials::new(
            &config.s3_access_key,
            &config.s3_secret_key,
            None,
            None,
            "static",
        );

        let mut s3_config_builder = aws_sdk_s3::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(config.s3_region.clone()))
            .credentials_provider(credentials.clone())
            .force_path_style(true); // Required for MinIO

        if let Some(endpoint) = &config.s3_endpoint {
            s3_config_builder = s3_config_builder.endpoint_url(endpoint);
        }

        let client = Client::from_conf(s3_config_builder.build());

        // Secondary client for presigning external URLs (e.g. host-facing localhost vs internal Docker minio)
        let mut presign_config_builder = aws_sdk_s3::config::Builder::new()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(config.s3_region.clone()))
            .credentials_provider(credentials)
            .force_path_style(true); // Required for MinIO path-style URLs

        let external_endpoint = config
            .s3_external_endpoint
            .as_ref()
            .or(config.s3_endpoint.as_ref());

        if let Some(endpoint) = external_endpoint {
            presign_config_builder = presign_config_builder.endpoint_url(endpoint);
        }

        let presign_client = Client::from_conf(presign_config_builder.build());

        let storage = Self {
            client,
            presign_client,
            bucket: config.s3_bucket.clone(),
        };

        // Ensure bucket exists (helpful for local MinIO setup)
        let _ = storage.ensure_bucket_exists().await;

        storage
    }

    pub async fn ensure_bucket_exists(&self) -> Result<(), AppError> {
        let check = self.client.head_bucket().bucket(&self.bucket).send().await;
        if check.is_err() {
            let _ = self
                .client
                .create_bucket()
                .bucket(&self.bucket)
                .send()
                .await;
        }
        Ok(())
    }

    pub async fn upload_chapter_html(
        &self,
        work_id: Uuid,
        chapter_id: Uuid,
        html_content: String,
    ) -> AppResult<String> {
        let key = format!("chapters/{}/{}.html", work_id, chapter_id);

        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(&key)
            .body(ByteStream::from(html_content.into_bytes()))
            .content_type("text/html; charset=utf-8")
            .send()
            .await
            .map_err(|e| AppError::StorageError(e.to_string()))?;

        Ok(key)
    }

    pub async fn fetch_chapter_html(&self, s3_blob_path: &str) -> AppResult<String> {
        let response = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(s3_blob_path)
            .send()
            .await
            .map_err(|e| AppError::StorageError(e.to_string()))?;

        let bytes = response
            .body
            .collect()
            .await
            .map_err(|e| AppError::StorageError(e.to_string()))?
            .into_bytes();

        String::from_utf8(bytes.to_vec())
            .map_err(|e| AppError::StorageError(format!("Invalid UTF-8 payload: {}", e)))
    }

    pub async fn upload_export(
        &self,
        key: &str,
        content_type: &str,
        data: Vec<u8>,
    ) -> AppResult<String> {
        self.client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .body(ByteStream::from(data))
            .content_type(content_type)
            .send()
            .await
            .map_err(|e| AppError::StorageError(e.to_string()))?;

        Ok(key.to_string())
    }

    pub async fn generate_presigned_download_url(
        &self,
        key: &str,
        filename: &str,
        expires_in_seconds: u64,
    ) -> AppResult<String> {
        let presigning_config =
            PresigningConfig::expires_in(Duration::from_secs(expires_in_seconds)).map_err(|e| {
                AppError::StorageError(format!("Failed to create presigning config: {}", e))
            })?;

        let presigned = self
            .presign_client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .response_content_disposition(format!("attachment; filename=\"{}\"", filename))
            .presigned(presigning_config)
            .await
            .map_err(|e| {
                AppError::StorageError(format!("Failed to generate presigned URL: {}", e))
            })?;

        Ok(presigned.uri().to_string())
    }

    pub async fn fetch_export(&self, key: &str) -> AppResult<Vec<u8>> {
        let response = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
            .map_err(|e| AppError::StorageError(e.to_string()))?;

        let bytes = response
            .body
            .collect()
            .await
            .map_err(|e| AppError::StorageError(e.to_string()))?
            .into_bytes();

        Ok(bytes.to_vec())
    }

    pub async fn export_exists(&self, key: &str) -> AppResult<bool> {
        match self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
        {
            Ok(_) => Ok(true),
            Err(e) => {
                let service_err = e.into_service_error();
                if service_err.is_not_found() {
                    Ok(false)
                } else {
                    // MinIO/S3 sometimes returns generic error on 404
                    Ok(false)
                }
            }
        }
    }

    pub async fn delete_export(&self, key: &str) -> AppResult<()> {
        let _ = self
            .client
            .delete_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await;
        Ok(())
    }

    pub async fn delete_work_exports(&self, work_id: Uuid) -> AppResult<()> {
        let epub_key = format!("exports/{}/export.epub", work_id);
        let pdf_key = format!("exports/{}/export.pdf", work_id);
        let _ = self.delete_export(&epub_key).await;
        let _ = self.delete_export(&pdf_key).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_generate_presigned_download_url() {
        let config = AppConfig {
            database_url: "postgres://localhost/ff2k".to_string(),
            redis_url: "redis://127.0.0.1".to_string(),
            server_host: "127.0.0.1".to_string(),
            server_port: 3000,
            base_url: "http://localhost:3000".to_string(),
            pepper_secret: "secret".to_string(),
            session_secret: "secret".to_string(),
            edge_hmac_secret: "secret".to_string(),
            s3_endpoint: Some("http://minio:9000".to_string()),
            s3_external_endpoint: Some("http://localhost:9000".to_string()),
            s3_bucket: "ff2k-private".to_string(),
            s3_region: "us-east-1".to_string(),
            s3_access_key: "minioadmin".to_string(),
            s3_secret_key: "minioadmin".to_string(),
            hibp_enabled: false,
            hibp_api_base_url: "https://api.pwnedpasswords.com".to_string(),
            hibp_timeout_ms: 1000,
            helpdesk_api_url: None,
            helpdesk_api_token: None,
            turnstile_site_key: None,
            turnstile_secret_key: None,
            turnstile_verify_url: "https://challenges.cloudflare.com/turnstile/v0/siteverify"
                .to_string(),
            embedding_service_url: None,
            embedding_model: "intfloat/multilingual-e5-small".to_string(),
            embedding_timeout_ms: 15000,
        };

        let storage = BlobStorageClient::new(&config).await;
        let url = storage
            .generate_presigned_download_url("exports/123/export.epub", "my-story.epub", 600)
            .await
            .expect("Presigned URL generation should succeed");

        assert!(url.contains("http://localhost:9000/ff2k-private/exports/123/export.epub"));
        assert!(!url.contains("minio:9000"));
        assert!(url.contains(
            "response-content-disposition=attachment%3B%20filename%3D%22my-story.epub%22"
        ));
        assert!(url.contains("X-Amz-Expires=600"));
        assert!(url.contains("X-Amz-Signature="));
    }
}
