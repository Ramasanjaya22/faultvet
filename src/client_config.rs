//! MCP config snippets for the clients. They are printed, never written, and
//! name the key's environment variable instead of holding a key.

use serde_json::{json, Value};

use crate::cli::Client;

/// The snippet that registers the executable at `exe`.
pub fn snippet(client: Client, exe: &str) -> Value {
    let server = |env: &str| {
        json!({
            "command": exe,
            "args": ["mcp"],
            "env": { "EXA_API_KEY": env }
        })
    };
    let typed = |env: &str| {
        let mut entry = server(env);
        entry["type"] = json!("stdio");
        json!({ "mcpServers": { "faultvet": entry } })
    };
    match client {
        Client::Generic => json!({
            "mcpServers": { "faultvet": server("<your-exa-api-key>") }
        }),
        Client::Cursor => typed("${env:EXA_API_KEY}"),
        // With no default, an unset variable reaches the server as literal text.
        Client::Claude => typed("${EXA_API_KEY:-}"),
        Client::Opencode => json!({
            "$schema": "https://opencode.ai/config.json",
            "mcp": {
                "faultvet": {
                    "type": "local",
                    "command": [exe, "mcp"],
                    "enabled": true,
                    "environment": { "EXA_API_KEY": "{env:EXA_API_KEY}" }
                }
            }
        }),
    }
}

/// Where the snippet goes.
pub fn destination(client: Client) -> &'static str {
    match client {
        Client::Generic => "your MCP client's config file",
        Client::Cursor => ".cursor/mcp.json (project) or ~/.cursor/mcp.json (all projects)",
        Client::Claude => ".mcp.json in the project root",
        Client::Opencode => "opencode.json (project) or ~/.config/opencode/opencode.json",
    }
}
