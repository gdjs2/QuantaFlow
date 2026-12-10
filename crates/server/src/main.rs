use std::{net::SocketAddr, sync::Arc};

use quantaflow_core::{CoreApi, CoreConfig, CoreEngine};
use quantaflow_server::{ServerConfig, router};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let bind: SocketAddr = args
        .next()
        .unwrap_or_else(|| "127.0.0.1:4179".into())
        .parse()?;
    let token = std::env::var("QUANTAFLOW_BEARER_TOKEN").ok();
    let origins = std::env::var("QUANTAFLOW_CORS_ORIGINS")
        .unwrap_or_else(|_| "http://localhost:5173,http://127.0.0.1:5173".into())
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect();

    let config = CoreConfig::with_system_backends(Arc::new(NoCredentials), None)?;
    let core = Arc::new(CoreEngine::new(config)?);
    let app = router(
        core as Arc<dyn CoreApi>,
        ServerConfig {
            bind,
            bearer_token: token,
            allowed_origins: origins,
            max_upload_bytes: 512 * 1024 * 1024,
        },
    )?;
    let listener = tokio::net::TcpListener::bind(bind).await?;
    println!("QuantaFlow service listening on http://{bind}");
    axum::serve(listener, app).await?;
    Ok(())
}

struct NoCredentials;

#[async_trait::async_trait]
impl quantaflow_core::protocols::ftp::FtpCredentialProvider for NoCredentials {
    async fn password(
        &self,
        _credential_id: &str,
    ) -> quantaflow_core::protocols::ProtocolResult<String> {
        Err(quantaflow_core::protocols::ProtocolError::AuthenticationFailed)
    }
}
