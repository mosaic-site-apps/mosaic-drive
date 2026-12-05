use aws_sdk_s3::Client;
use aws_config::meta::region::RegionProviderChain;
use aws_config::BehaviorVersion;
use aws_sdk_s3::config::Region;
use std::time::Duration;

#[derive(Clone)]
pub struct S3Client {
    pub client: Client,
}

impl S3Client {
    pub async fn new(access_key: String, secret_key: String, endpoint: String, region: Option<String>) -> Result<Self, anyhow::Error> {
        let credentials = aws_credential_types::Credentials::new(
            access_key,
            secret_key,
            None,
            None,
            "Static",
        );

        let region_provider = RegionProviderChain::first_try(
            region.map(Region::new).unwrap_or(Region::new("us-east-1"))
        );

        // Configure longer timeouts for large file operations
        let timeout_config = aws_config::timeout::TimeoutConfig::builder()
            .operation_timeout(Duration::from_secs(300))      // 5 min per operation
            .operation_attempt_timeout(Duration::from_secs(120)) // 2 min per attempt
            .connect_timeout(Duration::from_secs(30))         // 30s to connect
            .build();

        let config = aws_config::defaults(BehaviorVersion::latest())
            .credentials_provider(credentials)
            .region(region_provider)
            .timeout_config(timeout_config)
            .load()
            .await;

        let s3_config_builder = aws_sdk_s3::config::Builder::from(&config)
            .endpoint_url(endpoint)
            .force_path_style(true);

        let client = Client::from_conf(s3_config_builder.build());

        Ok(Self { client })
    }

    /// Create an empty folder marker in S3
    pub async fn create_folder(&self, bucket: &str, key: &str) -> Result<(), String> {
        let folder_key = if key.ends_with('/') { key.to_string() } else { format!("{}/", key) };

        self.client.put_object()
            .bucket(bucket)
            .key(&folder_key)
            .send()
            .await
            .map_err(|e| e.to_string())?;

        Ok(())
    }

    /// Delete an object from S3
    pub async fn delete_object(&self, bucket: &str, key: &str) -> Result<(), String> {
        self.client.delete_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .map_err(|e| e.to_string())?;

        Ok(())
    }

    /// Upload a file to S3
    pub async fn upload_file(
        &self,
        bucket: &str,
        key: &str,
        file_path: &str,
        _progress_callback: Option<Box<dyn Fn(u64, u64) + Send + Sync>>,
    ) -> Result<(), String> {
        let body = tokio::fs::read(file_path)
            .await
            .map_err(|e| format!("Failed to read file: {}", e))?;

        self.client.put_object()
            .bucket(bucket)
            .key(key)
            .body(body.into())
            .send()
            .await
            .map_err(|e| format!("Failed to upload: {}", e))?;

        Ok(())
    }
}
