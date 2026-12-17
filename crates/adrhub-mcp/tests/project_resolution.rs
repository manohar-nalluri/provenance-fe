//! Project and author resolution, through the MCP tool interface (ticket 01).

mod common;

use common::{TestEnv, call};
use serde_json::json;

#[tokio::test]
async fn ssh_and_https_clones_of_one_repo_are_the_same_project() {
    let mut env = TestEnv::new().await;
    env.link_project("github.com/acme/widgets").await;
    let ssh = env.repo(
        Some("git@github.com:Acme/Widgets.git"),
        Some("sam@example.com"),
    );
    let https = env.repo(
        Some("https://sam:token@GitHub.com:443/Acme/Widgets.git/"),
        Some("sam@example.com"),
    );
    let agent = env.connect().await;

    for repo in [ssh, https] {
        let text = call(&agent, "get_concepts", json!({ "repo_path": repo }))
            .await
            .ok();
        assert!(
            text.contains("github.com/acme/widgets"),
            "expected the Project identifier in: {text}"
        );
    }
}

#[tokio::test]
async fn a_folder_that_is_not_a_git_repo_is_an_error() {
    let mut env = TestEnv::new().await;
    let dir = env.plain_dir();
    let agent = env.connect().await;

    let err = call(&agent, "get_concepts", json!({ "repo_path": dir }))
        .await
        .err();
    assert!(err.contains("not inside a git repository"), "{err}");
}

#[tokio::test]
async fn a_path_that_does_not_exist_is_an_error() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    let err = call(
        &agent,
        "get_concepts",
        json!({ "repo_path": "/no/such/adrhub/repo" }),
    )
    .await
    .err();
    assert!(err.contains("does not exist"), "{err}");
}

#[tokio::test]
async fn a_repo_without_an_origin_remote_is_an_error() {
    let mut env = TestEnv::new().await;
    let repo = env.repo(None, Some("sam@example.com"));
    let agent = env.connect().await;

    let err = call(&agent, "get_concepts", json!({ "repo_path": repo }))
        .await
        .err();
    assert!(err.contains("no `origin` remote"), "{err}");
}

#[tokio::test]
async fn a_repo_without_user_email_is_an_error() {
    let mut env = TestEnv::new().await;
    env.link_project("github.com/acme/widgets").await;
    let repo = env.repo(Some("git@github.com:acme/widgets.git"), None);
    let agent = env.connect().await;

    let err = call(&agent, "get_concepts", json!({ "repo_path": repo }))
        .await
        .err();
    assert!(err.contains("user.email"), "{err}");
}

#[tokio::test]
async fn a_project_not_linked_in_adr_hub_is_an_error_and_is_not_created() {
    let mut env = TestEnv::new().await;
    let repo = env.repo(
        Some("git@github.com:acme/unlinked.git"),
        Some("sam@example.com"),
    );
    let agent = env.connect().await;

    for _ in 0..2 {
        let err = call(&agent, "get_concepts", json!({ "repo_path": repo }))
            .await
            .err();
        assert!(err.contains("github.com/acme/unlinked"), "{err}");
        assert!(err.contains("open the ADR Hub app"), "{err}");
    }
}

#[tokio::test]
async fn a_subfolder_of_the_repo_resolves_to_its_project() {
    let mut env = TestEnv::new().await;
    env.link_project("github.com/acme/widgets").await;
    let repo = env.repo(
        Some("git@github.com:acme/widgets.git"),
        Some("sam@example.com"),
    );
    let sub = repo.join("src/billing");
    std::fs::create_dir_all(&sub).unwrap();
    let agent = env.connect().await;

    let text = call(&agent, "get_concepts", json!({ "repo_path": sub }))
        .await
        .ok();
    assert!(text.contains("github.com/acme/widgets"), "{text}");
}

#[tokio::test]
async fn without_repo_path_or_roots_the_call_fails() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    let err = call(&agent, "get_concepts", json!({})).await.err();
    assert!(err.contains("repo_path"), "{err}");
}

#[tokio::test]
async fn without_repo_path_the_first_mcp_root_is_used() {
    let mut env = TestEnv::new().await;
    env.link_project("github.com/acme/widgets").await;
    let repo = env.repo(
        Some("git@github.com:acme/widgets.git"),
        Some("sam@example.com"),
    );
    let other = env.plain_dir();
    let agent = env.connect_with_roots(Some(vec![repo, other])).await;

    let text = call(&agent, "get_concepts", json!({})).await.ok();
    assert!(text.contains("github.com/acme/widgets"), "{text}");
}

#[tokio::test]
async fn instructions_on_connect_deprecate_repo_adrs_and_give_the_lookup_order() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    let instructions = agent
        .peer_info()
        .and_then(|info| info.instructions.clone())
        .expect("server sends instructions");
    assert!(instructions.contains("DEPRECATED"), "{instructions}");
    let id = instructions.find("Lookup by ID").expect("Lookup by ID");
    let concept = instructions
        .find("Lookup by Concept")
        .expect("Lookup by Concept");
    let files = instructions
        .find("Lookup by Files")
        .expect("Lookup by Files");
    assert!(
        id < concept && concept < files,
        "lookup order: {instructions}"
    );
    assert!(
        instructions.contains("cite its ADR ID in a code comment"),
        "{instructions}"
    );
    assert!(instructions.contains("never edited"), "{instructions}");
}

#[tokio::test]
async fn browser_requests_from_other_origins_are_rejected() {
    let env = TestEnv::new().await;
    let http = reqwest::Client::new();
    let initialize = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "browser", "version": "0" }
        }
    });
    let post = |origin: &'static str| {
        http.post(&env.url)
            .header("Origin", origin)
            .header("Accept", "application/json, text/event-stream")
            .json(&initialize)
            .send()
    };

    let evil = post("https://evil.example").await.unwrap();
    assert_eq!(evil.status(), reqwest::StatusCode::FORBIDDEN);
    let local = post("http://localhost:6274").await.unwrap();
    assert!(
        local.status().is_success(),
        "localhost origin got {}",
        local.status()
    );
}
