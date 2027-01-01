use super::*;
use axum::http::HeaderMap;
use hmac::{Hmac, Mac};
use sha2::Sha256;

fn hook() -> Hook {
    Hook {
        project: "api".into(),
        id: random_token(18),
        key: random_token(32),
        rule: Rule {
            mode: "selected".into(),
            branches: vec!["dev".into()],
            watch: vec!["preview".into()],
            max: 0,
            ..Default::default()
        },
    }
}
fn github(key: &str, body: &[u8]) -> HeaderMap {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).unwrap();
    mac.update(body);
    let mut headers = HeaderMap::new();
    headers.insert("x-github-event", "push".parse().unwrap());
    headers.insert(
        "x-hub-signature-256",
        format!(
            "sha256={}",
            data_encoding::HEXLOWER.encode(&mac.finalize().into_bytes())
        )
        .parse()
        .unwrap(),
    );
    headers
}
fn payload(repo: &str, reference: &str, revision: &str) -> Vec<u8> {
    serde_json::to_vec_pretty(
        &json!({"repository":{"clone_url":repo},"ref":reference,"after":revision}),
    )
    .unwrap()
}
const REPO: &str = "https://example.org/studio/api.git";

#[test]
fn github_push_binds_exact_request_bytes() {
    let h = hook();
    let mut body = payload(REPO, "refs/heads/dev", &"1".repeat(40));
    let headers = github(&h.key, &body);
    assert_eq!(verify_push(&h, &headers, &body).unwrap().0, "dev");
    body.push(b' ');
    assert!(verify_push(&h, &headers, &body).is_err());
    assert!(verify_push(&h, &HeaderMap::new(), &body).is_err());
}
#[test]
fn tags_deleted_branches_and_invalid_names_are_ignored() {
    let h = hook();
    for (name, rev) in [
        ("refs/tags/v1", "a"),
        ("refs/heads/dev", "0"),
        ("refs/heads/../local", "a"),
        ("refs/heads/main", "x"),
    ] {
        let body = payload(REPO, name, &rev.repeat(40));
        assert!(verify_push(&h, &github(&h.key, &body), &body).is_err())
    }
}
#[test]
fn gitlab_receives_only_its_registered_push_token() {
    let h = hook();
    let body=serde_json::to_vec(&json!({"project":{"git_http_url":REPO},"ref":"refs/heads/feature/one","after":"a".repeat(64)})).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("x-gitlab-event", "Push Hook".parse().unwrap());
    headers.insert("x-gitlab-token", h.key.parse().unwrap());
    assert_eq!(verify_push(&h, &headers, &body).unwrap().0, "feature/one");
    headers.insert("x-gitlab-token", "wrong".parse().unwrap());
    assert!(verify_push(&h, &headers, &body).is_err())
}

#[tokio::test]
async fn forwarded_hook_deduplicates_before_enqueuing_and_excludes_other_headers() -> Result<()> {
    let d = tempfile::tempdir()?;
    let node = Node::new(
        crate::store::Store::open(&d.path().join("db"))?,
        d.path().to_owned(),
        None,
    );
    let h = hook();
    node.db.save("hook:api", &h).await?;
    let body = payload(REPO, "refs/heads/not-selected", &"a".repeat(40));
    let mut headers = github(&h.key, &body);
    headers.insert("authorization", "irrelevant".parse()?);
    let data = forward_push(&h.id, &headers, &body);
    assert!(!data.to_string().contains("irrelevant"));
    assert_eq!(node.forwarded_push(&data).await?["updated"], 0);
    assert_eq!(node.forwarded_push(&data).await?["duplicate"], true);
    let other = payload(REPO, "refs/heads/dev", &"b".repeat(40));
    assert!(
        node.forwarded_push(&forward_push(&h.id, &headers, &other))
            .await
            .is_err()
    );
    assert!(node.deployments().await?.is_empty());
    Ok(())
}
#[tokio::test]
async fn pending_git_delivery_recovers_on_a_new_node_without_the_provider_secret() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("db");
    let h = hook();
    let body = payload(REPO, "refs/heads/not-selected", &"c".repeat(40));
    let headers = github(&h.key, &body);
    {
        let node = Node::new(
            crate::store::Store::open(&path)?,
            d.path().into(),
            Some(d.path().join("unavailable")),
        );
        node.db.save("hook:api", &h).await?;
        assert_eq!(node.webhook(&h.id, &headers, &body).await?["queued"], true);
        let jobs = node.db.list::<Value>("pending-push:").await?;
        assert_eq!(jobs.len(), 1);
        let stored = jobs[0].to_string();
        assert!(!stored.contains(&h.key) && !stored.contains(REPO));
    }
    let node = Node::new(crate::store::Store::open(&path)?, d.path().into(), None);
    node.resume_pushes().await?;
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !node.db.list::<Value>("pending-push:").await?.is_empty() {
            tokio::task::yield_now().await;
        }
        Ok::<(), anyhow::Error>(())
    })
    .await??;
    let duplicate = node.webhook(&h.id, &headers, &body).await?;
    assert_eq!(duplicate["duplicate"], true);
    assert_eq!(duplicate["queued"], false);
    Ok(())
}
#[tokio::test]
async fn stopped_instances_and_zero_creation_quota_never_dispatch_jobs() -> Result<()> {
    let d = tempfile::tempdir()?;
    let node = Node::new(
        crate::store::Store::open(&d.path().join("db"))?,
        d.path().to_owned(),
        None,
    );
    let mut h = hook();
    h.rule.mode = "all".into();
    let cfg: Config = serde_json::from_value(
        json!({"project":"api","instance":"preview","repo":REPO,"branch":"dev","method":"systemd","source":"app"}),
    )?;
    let item = Deployment {
        config: cfg,
        runtime: Default::default(),
    };
    node.db.save("instance:api:preview", &item).await?;
    assert_eq!(
        node.push_locked(
            &h,
            "dev",
            &digest(REPO.trim_end_matches(".git")),
            None,
            &"a".repeat(40)
        )
        .await?["updated"],
        0
    );
    assert_eq!(
        node.push_locked(
            &h,
            "new",
            &digest(REPO.trim_end_matches(".git")),
            None,
            &"a".repeat(40)
        )
        .await?["updated"],
        0
    );
    assert!(
        node.push_locked(
            &h,
            "dev",
            &digest("https://example.org/other"),
            None,
            &"a".repeat(40)
        )
        .await
        .is_err()
    );
    assert_eq!(node.deployments().await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn automation_cannot_replace_a_sibling_from_a_different_source() -> Result<()> {
    let d = tempfile::tempdir()?;
    let node = Node::new(
        crate::store::Store::open(&d.path().join("db"))?,
        d.path().to_owned(),
        None,
    );
    let mut h = hook();
    h.rule.mode = "all".into();
    h.rule.max = 1;
    for (name, repo) in [
        ("prod", REPO),
        ("feature-one", "https://example.org/other.git"),
    ] {
        let config: Config = serde_json::from_value(json!({
            "project":"api","instance":name,"repo":repo,"branch":"main",
            "method":"systemd","source":"app"
        }))?;
        node.db
            .save(
                &format!("instance:api:{name}"),
                &Deployment {
                    config,
                    runtime: Default::default(),
                },
            )
            .await?;
    }
    let result = node
        .push_locked(
            &h,
            "feature/one",
            &digest(REPO.trim_end_matches(".git")),
            None,
            &"a".repeat(40),
        )
        .await
        .unwrap_err();
    assert_eq!(
        crate::problem::presentation(&result).unwrap().key,
        "server.deploy.conflict"
    );
    assert!(
        result.to_string().contains("Conflicting instance names"),
        "{result}"
    );
    assert!(node.db.events(Some("deploy".into()), 10).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn signed_dependency_ref_is_ignored_even_by_all_branches_rule() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let node = Node::new(
        crate::store::Store::open(&temp.path().join("db"))?,
        temp.path().into(),
        None,
    );
    let mut h = hook();
    h.rule.mode = "all".into();
    h.rule.max = 2;
    node.db.save("hook:api", &h).await?;
    let body = payload(
        REPO,
        "refs/heads/arivo-deps-0123456789abcdef0123",
        &"b".repeat(40),
    );
    let reply = node.webhook(&h.id, &github(&h.key, &body), &body).await?;
    assert_eq!(reply, json!({"updated":0,"ignored":true}));
    assert!(node.webhook(&h.id, &HeaderMap::new(), &body).await.is_err());
    assert!(node.db.list::<Value>("pending-push:").await?.is_empty());
    Ok(())
}

#[test]
fn signed_provider_pair_preserves_ssh_port_prefix_and_nested_project() -> Result<()> {
    let h = hook();
    let github_body = serde_json::to_vec(&json!({"repository":{
        "clone_url":"https://code.example.org:8443/git/studio/api.git",
        "ssh_url":"git@code.example.org:studio/api.git", "full_name":"studio/api"
    },"ref":"refs/heads/dev","after":"a".repeat(40)}))?;
    let (_, _, _, alias) = verify_push(&h, &github(&h.key, &github_body), &github_body)?;
    let f = git_queue::fingerprint;
    assert_eq!(
        alias.as_ref(),
        Some(&f("ssh://git@code.example.org:22/studio/api")?)
    );
    for other in [
        "ssh://git@code.example.org:2200/studio/api",
        "ssh://git@code.example.org/git/studio/api",
        "ssh://git@other.example.org/studio/api",
        "ssh://git@code.example.org/studio/api-fork",
    ] {
        assert_ne!(alias.as_ref(), Some(&f(other)?));
    }
    assert_eq!(
        git_queue::ssh_alias("https://github.com/studio/api.git", None, None),
        Some(f("ssh://git@github.com/studio/api")?)
    );
    assert!(git_queue::ssh_alias(REPO, None, None).is_none());
    assert!(
        git_queue::ssh_alias(
            REPO,
            Some("git@example.org:studio/not-api.git"),
            Some("studio/api")
        )
        .is_none()
    );
    assert!(
        git_queue::ssh_alias(
            REPO,
            Some("ssh://git@example.org/studio/api.git?token=hidden"),
            None
        )
        .is_none()
    );
    assert!(git_queue::ssh_alias(REPO, Some("https://example.org/studio/api"), None).is_none());
    assert_ne!(f("https://example.org/studio/api.git.git")?, f(REPO)?);
    Ok(())
}
