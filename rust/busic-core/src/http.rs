use std::sync::OnceLock;
use std::time::Duration;

use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

fn ensure_rustls_provider() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

pub fn build_http_agent(timeout_secs: u64, follow_redirects: bool) -> Agent {
    ensure_rustls_provider();
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .build();
    let mut cfg = Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(timeout_secs)));
    if !follow_redirects {
        cfg = cfg.max_redirects(0);
    }
    cfg.build().into()
}

pub fn shared_agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| build_http_agent(15, true))
}

pub fn no_redirect_agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| build_http_agent(15, false))
}

pub fn long_poll_agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| build_http_agent(38, false))
}

/// Long-lived HTTP agent dedicated to audio streaming: no global or total-body wall-clock
/// deadline (so multi-minute tracks never time out mid-stream), while still bounding connect,
/// response headers, and individual stalled socket reads so the streamer can auto-reconnect.
pub fn stream_agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ensure_rustls_provider();
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::WebPki)
            .build();
        Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .timeout_global(None)
            .timeout_recv_body(None)
            .timeout_resolve(Some(Duration::from_secs(10)))
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_send_request(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(15)))
            .timeout_per_read(Some(Duration::from_secs(20)))
            .build()
            .into()
    })
}

pub fn extract_set_cookies<T>(resp: &ureq::http::Response<T>) -> Vec<String> {
    resp.headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok().map(ToString::to_string))
        .collect()
}

pub fn extract_cookie_map<T>(
    resp: &ureq::http::Response<T>,
) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for raw in extract_set_cookies(resp) {
        let pair = raw.split(';').next().unwrap_or("");
        if let Some((name, val)) = pair.split_once('=') {
            let k = name.trim();
            let v = val.trim();
            if !k.is_empty() && !v.is_empty() {
                out.insert(k.to_string(), v.to_string());
            }
        }
    }
    out
}

pub fn sha256_prefix_hex(input: &str, byte_count: usize) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(byte_count * 2);
    for b in digest.iter().take(byte_count) {
        out.push_str(&format!("{b:02x}"));
    }
    out
}
