use crate::{config::AppConfig, AppError, AppResult};
use aws_config::BehaviorVersion;
use aws_sdk_s3::{
    config::{Credentials, Region},
    primitives::ByteStream,
    Client,
};
use uuid::Uuid;

#[derive(Clone)]
pub struct BlobStorageClient {
    client: Client,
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
            .credentials_provider(credentials)
            .force_path_style(true); // Required for MinIO

        if let Some(endpoint) = &config.s3_endpoint {
            s3_config_builder = s3_config_builder.endpoint_url(endpoint);
        }

        let client = Client::from_conf(s3_config_builder.build());
        let storage = Self {
            client,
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
