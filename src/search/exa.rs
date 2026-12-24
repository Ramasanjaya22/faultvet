//! The Exa search API, the default [`SearchProvider`].

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{SearchHit, SearchProvider, SearchQuery, LANE_TIMEOUT};

pub const ENDPOINT: &str = "https://api.exa.ai/search";
pub const API_KEY_VAR: &str = "EXA_API_KEY";
/// Optional local test endpoint. Non-loopback HTTP is rejected.
pub const ENDPOINT_VAR: &str = "EXA_ENDPOINT";
/// Characters of highlight asked for per result. Exa's older `numSentences` and
/// `highlightsPerUrl` are deprecated.
pub const HIGHLIGHT_MAX_CHARS: usize = 600;

/// Two lines: what happened, then what to do.
pub const MISSING_KEY: &str = "EXA_API_KEY is not set, so nothing was searched.\n\
Set it, or run with --dry-run (MCP: dry_run: true) to see the queries without any network call.";

/// The key in the environment. A config placeholder nobody filled in, such as
/// an unexpanded `${EXA_API_KEY}`, is not a key.
pub fn key_from_env() -> Option<String> {
    let key = std::env::var(API_KEY_VAR).ok()?;
    let trimmed = key.trim();
    let placeholder = ["${", "{env:", "<"]
        .iter()
        .any(|start| trimmed.starts_with(start));
    (!trimmed.is_empty() && !placeholder).then_some(key)
}

pub struct ExaProvider {
    client: reqwest::Client,
    endpoint: reqwest::Url,
}

impl ExaProvider {
    pub fn new(api_key: &str) -> Result<Self> {
        let endpoint = endpoint_from_env()?;
        let mut key = HeaderValue::from_str(api_key.trim())
            .map_err(|_| anyhow!("{API_KEY_VAR} contains characters not allowed in a header"))?;
        key.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert("x-api-key", key);
        let client = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(LANE_TIMEOUT)
            // `endpoint_from_env` allows plaintext only to a loopback test server.
            .https_only(false)
            // A redirect would carry the key to another host.
            .redirect(Policy::none())
            .user_agent(concat!("faultvet/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("building the HTTP client")?;
        Ok(Self { client, endpoint })
    }

    pub fn from_env() -> Result<Self> {
        match key_from_env() {
            Some(key) => Self::new(&key),
            None => bail!(MISSING_KEY),
        }
    }
}

/// The JSON body sent for one lane.
pub fn request_body(query: &SearchQuery) -> Value {
    json!({
        "query": query.query,
        "numResults": query.num_results,
        "includeDomains": query.include_domains,
        "contents": { "highlights": { "maxCharacters": HIGHLIGHT_MAX_CHARS } },
    })
}

/// The default endpoint is fixed HTTPS. A loopback-only override permits an
/// actual local HTTP request in the zero-retry regression test. No error text
/// includes the URL, so an accidental credential in its userinfo cannot leak.
fn endpoint_from_env() -> Result<reqwest::Url> {
    let Ok(value) = std::env::var(ENDPOINT_VAR) else {
        return Ok(reqwest::Url::parse(ENDPOINT).expect("fixed Exa URL"));
    };
    let endpoint = reqwest::Url::parse(value.trim()).context("parsing EXA_ENDPOINT")?;
    let test_http =
        std::env::var_os("FAULTVET_TEST_HTTP").as_deref() == Some(std::ffi::OsStr::new("1"));
    let local_http = test_http
        && endpoint.scheme() == "http"
        && endpoint.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        });
    if endpoint.scheme() != "https" && !local_http {
        bail!(
            "EXA_ENDPOINT must use HTTPS (HTTP loopback additionally requires FAULTVET_TEST_HTTP=1)"
        );
    }
    if !endpoint.username().is_empty() || endpoint.password().is_some() {
        bail!("EXA_ENDPOINT must not contain credentials");
    }
    if endpoint.query().is_some() || endpoint.fragment().is_some() {
        bail!("EXA_ENDPOINT must not contain a query or fragment");
    }
    Ok(endpoint)
}

#[derive(Deserialize)]
struct Response {
    #[serde(default)]
    results: Vec<RawHit>,
}

#[derive(Deserialize)]
struct RawHit {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default, rename = "publishedDate")]
    published_date: Option<String>,
    #[serde(default)]
    highlights: Option<Vec<String>>,
}

/// Reads a response, tolerating missing and null fields.
pub fn parse_response(body: &str) -> Result<Vec<SearchHit>> {
    let response: Response =
        serde_json::from_str(body).context("Exa returned a response that is not search JSON")?;
    Ok(response
        .results
        .into_iter()
        .filter_map(|raw| {
            Some(SearchHit {
                url: raw.url.filter(|u| !u.is_empty())?,
                title: raw.title.unwrap_or_default(),
                published_date: raw.published_date,
                highlights: raw.highlights.unwrap_or_default(),
            })
        })
        .collect())
}

#[async_trait]
impl SearchProvider for ExaProvider {
    fn name(&self) -> &'static str {
        "exa"
    }

    async fn search(&self, query: SearchQuery) -> Result<Vec<SearchHit>> {
        let response = self
            .client
            .post(self.endpoint.clone())
            .json(&request_body(&query))
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .context("Exa request failed")?;
        let status = response.status();
        if !status.is_success() {
            let hint = match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => " (check EXA_API_KEY)",
                StatusCode::PAYMENT_REQUIRED => " (check the Exa account's credits)",
                StatusCode::TOO_MANY_REQUESTS => " (rate limited, retry shortly)",
                _ => "",
            };
            bail!("Exa returned HTTP {}{hint}", status.as_u16());
        }
        let body = response
            .text()
            .await
            .map_err(reqwest::Error::without_url)
            .context("reading the Exa response")?;
        parse_response(&body)
    }
}
