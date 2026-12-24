//! Helper for `bench/ab-test.ts`: runs faultvet's own ranking and signal rules
//! over Exa responses that were already saved. It never touches the network.
//!
//! stdin: `{"stderr": "...", "responses": {"issues": {"status": 200, "body": "..."}, ...}}`
//! stdout: the same JSON report `faultvet diagnose --json` prints.

use std::collections::HashMap;
use std::io::Read;

use anyhow::{bail, Result};
use async_trait::async_trait;
use faultvet::pipeline::{investigate, prepare_local, Request};
use faultvet::search::exa::parse_response;
use faultvet::search::{SearchHit, SearchProvider, SearchQuery, LANE_TIMEOUT};
use serde::Deserialize;

#[derive(Deserialize)]
struct Input {
    stderr: String,
    responses: HashMap<String, Saved>,
}

#[derive(Deserialize)]
struct Saved {
    status: u16,
    body: String,
}

struct Replay(HashMap<String, Saved>);

#[async_trait]
impl SearchProvider for Replay {
    fn name(&self) -> &'static str {
        "replay"
    }

    async fn search(&self, query: SearchQuery) -> Result<Vec<SearchHit>> {
        match self.0.get(query.lane.label()) {
            Some(saved) if saved.status == 200 => parse_response(&saved.body),
            Some(saved) => bail!("saved response has HTTP {}", saved.status),
            None => bail!("no saved response for this lane"),
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    let input: Input = serde_json::from_str(&text)?;
    let report = prepare_local(&Request {
        stderr: input.stderr,
        // Large enough that nothing is cut from the report.
        max_tokens: 100_000,
        ..Request::default()
    })?;
    let dossier = investigate(&report, &Replay(input.responses), LANE_TIMEOUT).await?;
    println!("{}", faultvet::output::json(&report, &dossier));
    Ok(())
}
