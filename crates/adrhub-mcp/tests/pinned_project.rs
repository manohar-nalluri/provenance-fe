//! A Chat's connection is pinned to one Project (ADR 0008).

mod common;

use common::{TestEnv, call};
use serde_json::json;

#[tokio::test]
async fn a_pinned_connection_without_repo_path_uses_its_project() {
    let mut env = TestEnv::new().await;
    env.link_project("github.com/acme/widgets").await;
    let repo = env.repo(Some("git@github.com:acme/widgets.git"), Some("sam@example.com"));
    let agent = env.connect_pinned(&repo).await;

    let text = call(&agent, "get_concepts", json!({})).await.ok();
    assert!(text.contains("github.com/acme/widgets"), "{text}");
}

#[tokio::test]
async fn a_pinned_connection_accepts_a_folder_inside_its_repo() {
    let mut env = TestEnv::new().await;
    env.link_project("github.com/acme/widgets").await;
    let repo = env.repo(Some("git@github.com:acme/widgets.git"), Some("sam@example.com"));
    let inner = repo.join("src");
    std::fs::create_dir_all(&inner).unwrap();
    let agent = env.connect_pinned(&repo).await;

    let text = call(&agent, "get_concepts", json!({ "repo_path": inner })).await.ok();
    assert!(text.contains("github.com/acme/widgets"), "{text}");
}

#[tokio::test]
async fn a_pinned_connection_refuses_another_projects_repo() {
    let mut env = TestEnv::new().await;
    env.link_project("github.com/acme/widgets").await;
    env.link_project("github.com/acme/secret").await;
    let mine = env.repo(Some("git@github.com:acme/widgets.git"), Some("sam@example.com"));
    let other = env.repo(Some("git@github.com:acme/secret.git"), Some("sam@example.com"));
    let agent = env.connect_pinned(&mine).await;

    for tool in ["get_concepts", "list_adrs", "list_specs"] {
        let err = call(&agent, tool, json!({ "repo_path": other })).await.err();
        assert!(err.contains("outside this Chat's Project"), "{tool}: {err}");
        assert!(!err.contains("acme/secret"), "{tool} leaked the other Project: {err}");
    }
}

#[tokio::test]
async fn a_pinned_connection_refuses_writes_to_another_project() {
    let mut env = TestEnv::new().await;
    env.link_project("github.com/acme/widgets").await;
    env.link_project("github.com/acme/secret").await;
    let mine = env.repo(Some("git@github.com:acme/widgets.git"), Some("sam@example.com"));
    let other = env.repo(Some("git@github.com:acme/secret.git"), Some("sam@example.com"));
    let agent = env.connect_pinned(&mine).await;

    let err = call(
        &agent,
        "create_concept",
        json!({ "repo_path": other, "concept": "Tax rounding" }),
    )
    .await
    .err();
    assert!(err.contains("outside this Chat's Project"), "{err}");
}

#[tokio::test]
async fn an_unpinned_connection_still_reaches_any_linked_project() {
    let mut env = TestEnv::new().await;
    env.link_project("github.com/acme/secret").await;
    let other = env.repo(Some("git@github.com:acme/secret.git"), Some("sam@example.com"));
    let agent = env.connect().await;

    let text = call(&agent, "get_concepts", json!({ "repo_path": other })).await.ok();
    assert!(text.contains("github.com/acme/secret"), "{text}");
}
