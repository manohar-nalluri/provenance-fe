//! The Mac app's own actions on records (resolving conflicts, accepting records and Rule
//! Checks) go through the running ADR Hub server's app-only tools, so the server applies its
//! rules to every write, never the app writing the Local DB directly.

use std::path::Path;

use adrhub_mcp::{APP_HEADER, Choice, ImportChoice};
use rmcp::{
    ServiceExt,
    model::CallToolRequestParams,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};

/// Calls one of the server's app-only `tool`s at `url` (its `/mcp` endpoint).
///
/// Returns:
///     The server's answer, or its error text.
pub async fn call_app_tool(url: &str, tool: &str, arguments: Value) -> Result<String, String> {
    let Value::Object(arguments) = arguments else {
        return Err(format!("{tool}: arguments must be an object"));
    };
    let headers = std::collections::HashMap::from([(
        http::HeaderName::from_static(APP_HEADER),
        http::HeaderValue::from_static("provenance"),
    )]);
    let config = StreamableHttpClientTransportConfig::with_uri(url).custom_headers(headers);
    let client = ()
        .serve(StreamableHttpClientTransport::from_config(config))
        .await
        .map_err(|e| format!("could not reach the ADR Hub server at {url}: {e}"))?;
    let result = client
        .call_tool(CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments))
        .await;
    let _ = client.cancel().await;
    let result = result.map_err(|e| format!("{tool} failed: {e}"))?;
    let text = result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n");
    if result.is_error.unwrap_or(false) {
        Err(format!("the ADR Hub server refused {tool}: {text}"))
    } else {
        Ok(text)
    }
}

pub fn resolve_conflict_args(repo: &Path, conflict_id: &str, choice: Choice, reason: Option<&str>) -> Value {
    let choice = match choice {
        Choice::Theirs => "theirs",
        Choice::Superseded => "superseded",
    };
    let mut args = json!({ "repo_path": repo, "conflict_id": conflict_id, "choice": choice });
    if let (Some(reason), Value::Object(map)) = (reason, &mut args) {
        map.insert("reason".to_owned(), Value::String(reason.to_owned()));
    }
    args
}

pub fn settle_import_conflict_args(repo: &Path, id: &str, choice: ImportChoice) -> Value {
    json!({ "repo_path": repo, "conflict_id": id, "choice": choice.as_str() })
}

pub fn set_status_args(repo: &Path, adr_id: &str, status: &str) -> Value {
    json!({ "repo_path": repo, "id": adr_id, "status": status })
}

pub fn accept_rule_checks_args(repo: &Path, adr_id: &str) -> Value {
    json!({ "repo_path": repo, "id": adr_id })
}

/// Whether the server's answer to `accept_rule_checks` says some were accepted.
pub fn accepted_some(answer: &str) -> bool {
    answer.starts_with("Accepted")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_args_should_name_the_choice_and_keep_a_reason() {
        let args = resolve_conflict_args(Path::new("/r"), "abc", Choice::Superseded, Some("why"));
        assert_eq!(args["choice"], "superseded");
        assert_eq!(args["reason"], "why");
        let args = resolve_conflict_args(Path::new("/r"), "abc", Choice::Theirs, None);
        assert_eq!(args["choice"], "theirs");
        assert!(args.get("reason").is_none());
    }
}
