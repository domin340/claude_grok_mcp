//! The only code that talks to xAI. The address is fixed; no option changes it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use ureq::Agent;
use ureq::http::{HeaderValue, Response};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use zeroize::Zeroizing;

use crate::secret::Key;

const XAI: &str = "https://api.grok.com";
const MAX_REPLY: u64 = 4 * 1024 * 1024;

/// What went wrong, never in xAI's own words: an error page could repeat the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrokError {
    /// The request never reached xAI.
    NotSent,
    /// xAI answered with this status and did no work.
    Rejected(u16),
    /// xAI may have done the work and charged for it.
    Unclear,
}

impl GrokError {
    /// Holds at most xAI's status number, which can't carry the key.
    pub fn message(self) -> String {
        let text = match self {
            Self::NotSent => "xAI could not be reached over a secure connection. Nothing was sent.",
            Self::Rejected(401 | 403) => {
                "xAI refused the API key. The person should check it in the xAI console and, if needed, run set-key again."
            }
            Self::Rejected(402) => "xAI says the account has no credit left.",
            Self::Rejected(404) => "xAI doesn't offer this model to this API key.",
            Self::Rejected(429) => "xAI's rate or credit limit was reached. Try again later.",
            Self::Rejected(300..=399) => "xAI's address redirected. The program doesn't follow redirects, so the key went nowhere else.",
            Self::Rejected(400) => "xAI refused the request. xAI also answers this way when the API key is incorrect.",
            Self::Rejected(_) => "xAI refused the request.",
            Self::Unclear => {
                "xAI didn't give a usable answer. It may still have charged for the search, so the estimated cost stays counted. Don't retry without asking the person."
            }
        };
        match self {
            Self::Rejected(status) => format!("{text} (status {status})"),
            _ => text.to_owned(),
        }
    }

    /// The same for `check`, which asks for no model and costs nothing.
    pub fn check_message(self) -> String {
        match self {
            // The request is fixed, so the key is the likely cause.
            Self::Rejected(400) => "xAI most likely doesn't recognise the API key. Create a new key in the xAI console, copy all of it and run set-key again. (status 400)".into(),
            Self::Rejected(404) => "xAI's list of models wasn't found at the address this program uses. (status 404)".into(),
            Self::Unclear => "xAI didn't give a usable answer. The check is free, so you can try it again.".into(),
            _ => self.message(),
        }
    }
}

pub struct Grok {
    agent: Agent,
    address: String,
}

impl Grok {
    pub fn new() -> Self {
        Self::at(XAI.to_owned(), true)
    }

    /// Tests only: a stand-in server on this computer.
    #[cfg(test)]
    pub fn fake(port: u16) -> Self {
        Self::at(format!("http://127.0.0.1:{port}"), false)
    }

    #[cfg(test)]
    pub fn fake_https_only(port: u16) -> Self {
        Self::at(format!("http://127.0.0.1:{port}"), true)
    }

    #[cfg(test)]
    pub fn address(&self) -> &str {
        &self.address
    }

    fn at(address: String, https_only: bool) -> Self {
        // rustls prefers its other crypto library, which adds protection against future quantum
        // computers but is far larger. This one is smaller, and the key can be replaced any time.
        #[allow(deprecated)]
        let crypto = Arc::new(rustls::crypto::ring::default_provider());
        // Built-in public certificates only, so a certificate added to this PC can't
        // be used to read the traffic.
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::WebPki)
            .unversioned_rustls_crypto_provider(crypto)
            .build();
        let agent = Agent::config_builder()
            .https_only(https_only)
            .tls_config(tls)
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .user_agent("grok-mcp")
            // Don't keep the connection, and the key in its buffers, after the reply.
            .max_idle_connections(0)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_global(Some(Duration::from_secs(if cfg!(test) { 2 } else { 240 })))
            .build()
            .new_agent();
        Self { agent, address }
    }

    fn header(key: &Key) -> Result<HeaderValue, GrokError> {
        let text = Zeroizing::new(format!("Bearer {}", key.expose()));
        let mut value = HeaderValue::from_str(&text).map_err(|_| GrokError::NotSent)?;
        value.set_sensitive(true);
        Ok(value)
    }

    /// Asks Grok a question. This costs money.
    pub fn ask(&self, key: &Key, body: &Value) -> Result<Value, GrokError> {
        let body = serde_json::to_vec(body).map_err(|_| GrokError::NotSent)?;
        let reply = self
            .agent
            .post(format!("{}/v1/responses", self.address))
            .header("Authorization", Self::header(key)?)
            .header("Content-Type", "application/json")
            .send(&body[..]);
        read(reply)
    }

    /// The models this key may use. This is free.
    pub fn models(&self, key: &Key) -> Result<Vec<String>, GrokError> {
        let reply = self
            .agent
            .get(format!("{}/v1/models", self.address))
            .header("Authorization", Self::header(key)?)
            .call();
        let reply = read(reply)?;
        let list = reply["data"].as_array().ok_or(GrokError::Unclear)?;
        Ok(list.iter().filter_map(|m| m["id"].as_str()).map(str::to_owned).collect())
    }
}

fn read(reply: Result<Response<ureq::Body>, ureq::Error>) -> Result<Value, GrokError> {
    use ureq::{Error, Timeout};
    let mut reply = reply.map_err(|e| match e {
        Error::HostNotFound
        | Error::ConnectionFailed
        | Error::Tls(_)
        | Error::Rustls(_)
        | Error::Http(_)
        | Error::BadUri(_)
        | Error::RequireHttpsOnly(_)
        | Error::Timeout(Timeout::Resolve | Timeout::Connect) => GrokError::NotSent,
        _ => GrokError::Unclear,
    })?;
    match reply.status().as_u16() {
        200 => {}
        status @ 300..=499 => return Err(GrokError::Rejected(status)),
        _ => return Err(GrokError::Unclear),
    }
    let bytes =
        reply.body_mut().with_config().limit(MAX_REPLY).read_to_vec().map_err(|_| GrokError::Unclear)?;
    serde_json::from_slice(&bytes).map_err(|_| GrokError::Unclear)
}
