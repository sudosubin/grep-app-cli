use anyhow::{Context, Result};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation},
    service::{RoleClient, RunningService},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::Value;
use std::time::Duration;

use crate::cli::Cli;

const MCP_ENDPOINT: &str = "https://mcp.grep.app";
const MAX_ATTEMPTS: u32 = 3;
const RETRY_BASE_DELAY: Duration = Duration::from_millis(250);

pub type Client = RunningService<RoleClient, ClientConfig>;

fn http_client() -> Result<reqwest::Client> {
    // Keep bundled roots alongside system roots or SSL_CERT_FILE / SSL_CERT_DIR overrides.
    let mut roots =
        rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let (valid, invalid) =
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    anyhow::ensure!(
        valid > 0 || invalid == 0,
        "No valid native CA certificates found"
    );
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let tls = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();

    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(0)
        .build()
        .context("Failed to build MCP HTTP client")
}

pub async fn search(query: &str, cli: &Cli) -> Result<(String, Client)> {
    let transport = StreamableHttpClientTransport::with_client(
        http_client()?,
        StreamableHttpClientTransportConfig::with_uri(MCP_ENDPOINT),
    );
    let client_info = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
    );

    let service = client_info
        .serve(transport)
        .await
        .context("Failed to connect to mcp.grep.app")?;

    let request =
        || CallToolRequestParams::new("searchGitHub").with_arguments(build_arguments(query, cli));

    let mut result = service.call_tool(request()).await;
    for attempt in 1..MAX_ATTEMPTS {
        if result.is_ok() {
            break;
        }
        tokio::time::sleep(RETRY_BASE_DELAY * attempt).await;
        result = service.call_tool(request()).await;
    }
    let result = result.context("Failed to call searchGitHub tool")?;

    let text = result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.as_str()))
        .collect::<Vec<_>>()
        .join("\n");

    Ok((text, service))
}

fn build_arguments(query: &str, cli: &Cli) -> serde_json::Map<String, Value> {
    let mut args = serde_json::Map::new();
    args.insert("query".into(), Value::String(query.into()));
    args.insert("matchCase".into(), Value::Bool(cli.match_case));
    args.insert("matchWholeWords".into(), Value::Bool(cli.match_whole_words));
    args.insert("useRegexp".into(), Value::Bool(cli.use_regexp));

    if let Some(ref repo) = cli.repo {
        args.insert("repo".into(), Value::String(repo.clone()));
    }
    if let Some(ref path) = cli.path {
        args.insert("path".into(), Value::String(path.clone()));
    }
    if !cli.language.is_empty() {
        let langs = cli
            .language
            .iter()
            .map(|l| Value::String(l.clone()))
            .collect();
        args.insert("language".into(), Value::Array(langs));
    }
    args
}
