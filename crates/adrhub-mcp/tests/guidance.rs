//! Guidance: guide topics, MCP prompts and tool descriptions, through the MCP interface
//! (ticket 08).

mod common;

use common::{TestEnv, call};
use rmcp::model::GetPromptRequestParams;
use serde_json::json;

const TOPICS: [&str; 4] = ["interview", "authoring", "review", "reconciliation"];

/// The always-true rules every piece of guidance must carry (spec user stories 73–76).
#[track_caller]
fn carries_the_ground_rules(text: &str) {
    let lower = text.to_lowercase();
    assert!(
        lower.contains("deprecated"),
        "repo files deprecated: {text}"
    );
    let id = text.find("Lookup by ID").expect("Lookup by ID");
    let concept = text.find("Lookup by Concept").expect("Lookup by Concept");
    let files = text.find("Lookup by Files").expect("Lookup by Files");
    assert!(id < concept && concept < files, "lookup order: {text}");
    assert!(lower.contains("code comment"), "cite ADR IDs: {text}");
    assert!(lower.contains("never edited"), "never edited: {text}");
    assert!(lower.contains("supersede"), "supersede: {text}");
}

#[tokio::test]
async fn each_guide_topic_is_served_with_the_ground_rules() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    // Guidance needs no Project: it works with neither repo_path nor roots.
    let interview = call(&agent, "get_guide", json!({ "topic": "interview" }))
        .await
        .ok();
    let authoring = call(&agent, "get_guide", json!({ "topic": " Authoring " }))
        .await
        .ok();
    let review = call(&agent, "get_guide", json!({ "topic": "review" }))
        .await
        .ok();

    for text in [&interview, &authoring, &review] {
        carries_the_ground_rules(text);
    }
    // Each topic walks through its own workflow's tools.
    assert!(interview.contains("get_concepts"), "{interview}");
    assert!(interview.contains("list_adrs"), "{interview}");
    assert!(authoring.contains("create_spec"), "{authoring}");
    assert!(authoring.contains("create_adr"), "{authoring}");
    assert!(review.contains("get_adrs_for_files"), "{review}");
    assert_ne!(interview, authoring);
    assert_ne!(authoring, review);
}

#[tokio::test]
async fn unknown_guide_topic_is_an_error_listing_the_topics() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    let err = call(&agent, "get_guide", json!({ "topic": "deploy" }))
        .await
        .err();
    assert!(err.contains("`deploy`"), "{err}");
    for topic in TOPICS {
        assert!(err.contains(topic), "{err}");
    }
}

#[tokio::test]
async fn prompts_carry_the_same_text_as_the_guide_topics() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    let prompts = agent.list_all_prompts().await.expect("list prompts");
    let mut names: Vec<&str> = prompts.iter().map(|p| p.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["adr-authoring", "adr-interview", "adr-reconciliation", "adr-review"]
    );
    for prompt in &prompts {
        let description = prompt.description.as_deref().unwrap_or_default();
        assert!(
            !description.trim().is_empty(),
            "{} has no description",
            prompt.name
        );
    }

    for topic in TOPICS {
        let guide = call(&agent, "get_guide", json!({ "topic": topic }))
            .await
            .ok();
        let prompt = agent
            .get_prompt(GetPromptRequestParams::new(format!("adr-{topic}")))
            .await
            .expect("get prompt");
        let text: Vec<String> = prompt
            .messages
            .iter()
            .filter_map(|m| m.content.as_text().map(|t| t.text.clone()))
            .collect();
        assert_eq!(text, [guide], "adr-{topic}");
    }
}

#[tokio::test]
async fn every_tool_is_the_specs_and_says_when_to_use_it() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    let tools = agent.list_all_tools().await.expect("list tools");
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    names.sort_unstable();
    // The spec's tool list, plus the Mac app's reconciliation tools and its app-only tools
    // (resolve_conflict, set_adr_status, accept_rule_checks), which refuse Agents: no Agent tool
    // edits a Decision Record or Spec, or Supersedes a Spec.
    assert_eq!(
        names,
        [
            "accept_rule_checks",
            "add_aliases",
            "create_adr",
            "create_concept",
            "create_spec",
            "get_adr",
            "get_adr_history",
            "get_adrs_by_concept",
            "get_adrs_for_files",
            "get_concepts",
            "get_guide",
            "get_spec",
            "import_adr_file",
            "import_glossary_file",
            "import_spec_file",
            "list_adrs",
            "list_specs",
            "permission_prompt",
            "record_blocked_paths",
            "resolve_conflict",
            "set_adr_status",
            "skip_adr_file",
        ]
    );
    for tool in &tools {
        let description = tool.description.as_deref().unwrap_or_default();
        assert!(
            description.contains("Use "),
            "{} does not say when to use it: {description}",
            tool.name
        );
    }
}

#[tokio::test]
async fn guidance_says_to_create_a_concept_before_tagging_a_record_with_it() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    // The ground rules, so every topic carries the Concept workflow.
    for topic in TOPICS {
        let guide = call(&agent, "get_guide", json!({ "topic": topic }))
            .await
            .ok();
        let rules = guide
            .split("## Ground rules")
            .nth(1)
            .and_then(|rest| rest.split("## Workflow").next())
            .unwrap_or_else(|| panic!("no ground rules: {guide}"));
        assert!(rules.contains("get_concepts"), "{topic}: {rules}");
        assert!(rules.contains("create_concept"), "{topic}: {rules}");
    }
    let authoring = call(&agent, "get_guide", json!({ "topic": "authoring" }))
        .await
        .ok();
    let workflow = authoring.split("## Workflow").nth(1).unwrap();
    assert!(workflow.contains("create_concept"), "{workflow}");
    assert!(!workflow.contains("new ones are added"), "{workflow}");

    let tools = agent.list_all_tools().await.expect("list tools");
    for name in ["create_adr", "get_concepts"] {
        let tool = tools.iter().find(|t| t.name == name).expect(name);
        let description = tool.description.as_deref().unwrap_or_default();
        assert!(
            description.contains("create_concept"),
            "{name}: {description}"
        );
    }
    let create_adr = tools.iter().find(|t| t.name == "create_adr").unwrap();
    let schema = serde_json::to_string(&create_adr.input_schema).unwrap();
    assert!(!schema.contains("new ones are added"), "{schema}");
}

/// A Citation of a Superseded record stays as written: Lookup by ID already answers with the
/// latest record in its chain, and the Citation Check treats a rewrite as a removal.
#[tokio::test]
async fn review_keeps_citations_of_superseded_records() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    let review = call(&agent, "get_guide", json!({ "topic": "review" }))
        .await
        .ok();
    let workflow = review.split("## Workflow").nth(1).unwrap();
    let lower = workflow.to_lowercase();
    assert!(!lower.contains("updated to the latest"), "{workflow}");
    assert!(lower.contains("never remove or rewrite"), "{workflow}");
    assert!(
        lower.contains("superseded is not a reason"),
        "{workflow}"
    );
}

/// Decision Review starts deterministic and cheap: `check --base`, then only the governed records.
#[tokio::test]
async fn review_runs_the_citation_check_first_and_skips_the_model_when_nothing_is_governed() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    let review = call(&agent, "get_guide", json!({ "topic": "review" }))
        .await
        .ok();
    let workflow = review.split("## Workflow").nth(1).unwrap();
    assert!(workflow.contains("check --base"), "{workflow}");
    assert!(workflow.contains("governed"), "{workflow}");
    assert!(workflow.to_lowercase().contains("stop"), "{workflow}");
}

#[tokio::test]
async fn the_reconciliation_guide_says_to_detect_where_the_repo_keeps_its_records() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    let guide = call(&agent, "get_guide", json!({ "topic": "reconciliation" }))
        .await
        .ok();

    assert!(guide.contains("record_blocked_paths"), "{guide}");
    for hint in ["docs/adr/", "CONTEXT.md", ".specify/", ".kiro/specs/", "openspec/", "docs/superpowers/specs/", "docs/prd.md"] {
        assert!(guide.contains(hint), "no hint {hint}: {guide}");
    }
    assert!(guide.contains("not on this list"), "{guide}");
}

#[tokio::test]
async fn guidance_says_blocked_paths_are_off_limits_and_lookup_by_files_is_automatic() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;
    let instructions = agent
        .peer_info()
        .and_then(|info| info.instructions.clone())
        .expect("server sends instructions");
    let mut texts = vec![instructions];
    for topic in TOPICS {
        texts.push(call(&agent, "get_guide", json!({ "topic": topic })).await.ok());
    }
    for text in &texts {
        assert!(text.contains("Blocked Path"), "{text}");
        assert!(text.contains("before you edit a file"), "{text}");
    }
}
