use anyhow::{Context, Result};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation},
    service::{RoleClient, RunningService},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use std::time::Duration;

use crate::cli::Cli;

const MCP_ENDPOINT: &str = "https://mcp.grep.app";
const RETRY_DELAYS_MS: [u64; 2] = [250, 500];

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
    let config = ClientConfig::new(
        ClientCapabilities::default(),
        Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
    );

    let service = config
        .serve(transport)
        .await
        .context("Failed to connect to mcp.grep.app")?;

    let mut result = service.call_tool(search_request(query, cli)).await;
    for delay in RETRY_DELAYS_MS {
        if result.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(delay)).await;
        result = service.call_tool(search_request(query, cli)).await;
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

fn search_request(query: &str, cli: &Cli) -> CallToolRequestParams {
    let mut args = rmcp::object!({
        "query": query,
        "matchCase": cli.match_case,
        "matchWholeWords": cli.match_whole_words,
        "useRegexp": cli.use_regexp,
        "repo": cli.repo,
        "path": cli.path,
        "language": (!cli.language.is_empty()).then_some(&cli.language),
    });
    args.retain(|_, value| !value.is_null());
    CallToolRequestParams::new("searchGitHub").with_arguments(args)
}
