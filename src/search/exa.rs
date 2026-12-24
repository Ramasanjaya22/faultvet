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
}

impl ExaProvider {
    pub fn new(api_key: &str) -> Result<Self> {
        let mut key = HeaderValue::from_str(api_key.trim())
            .map_err(|_| anyhow!("{API_KEY_VAR} contains characters not allowed in a header"))?;
        key.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert("x-api-key", key);
        let client = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(LANE_TIMEOUT)
            .https_only(true)
            // A redirect would carry the key to another host.
            .redirect(Policy::none())
            .user_agent(concat!("faultvet/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("building the HTTP client")?;
        Ok(Self { client })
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
            .post(ENDPOINT)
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
