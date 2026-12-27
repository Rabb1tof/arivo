use super::*;

#[test]
fn rejects_guests_reusing_a_deploy_token_or_picking_other_paths() -> Result<()> {
    let selection = json!({"id":"app:prod","artifact":"a".repeat(40),"release":"active",
        "base":"main","changes":[{"source":PYTHON,"name":"sample","version":"1.0.1","target":"2.0.0"}]});
    Request::parse(selection.clone(), false, false)?;
    for (field, input) in [
        ("source", "../requirements.txt"),
        ("source", "Cargo.lock"),
        ("version", "^1.0"),
        ("target", "latest"),
        ("target", "1.0.1"),
        ("name", "@team/lib"),
    ] {
        let mut modified = selection.clone();
        modified["changes"][0][field] = json!(input);
        assert!(Request::parse(modified, false, false).is_err());
    }
    let mut request = selection.clone();
    request["confirm"] = json!(true);
    request["approval"] = json!({"repo":"https://git.test/team/app","files":[PYTHON],"branch":"proposed","plan":"abc"});
    assert_eq!(review_query(&request)?["changes"], selection["changes"]);
    assert!(owner_grant(&request).is_err());
    request["write"] = json!({"login":"owner","token":"fake-local-access"});
    assert!(review_query(&request).is_err());
    assert_eq!(owner_grant(&request)?, request["write"]);
    Ok(())
}

use crate::deploy::Runtime;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::fs;

fn git_cmd(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("/usr/bin/git")
        .current_dir(dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/nonexistent")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.email=test@fixture.invalid",
            "-c",
            "user.name=Test",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8(out.stdout).unwrap()
}

const REPO: &str = "https://git.example.test/prefix/team/demo.git";
const REQUIREMENTS: &str = "# Зависимости\r\n--index-url https://login:private-source@packages.example.test/simple\r\nsample==1.0.1  # private-comment\r\nother==3.4.5";
const PACKAGE: &str = "{\r\n  \"name\": \"fixture\", \"version\": \"1.2.3\", \"scripts\": {\"install\":\"private-script\"},\r\n  \"dependencies\": { \"widget\": \"1.2.3\" }\r\n}\r\n";

fn checksum(n: u8) -> String {
    format!("sha512-{}", STANDARD.encode([n; 64]))
}

fn package_lock(format: u8) -> String {
    let current = json!({"version":"1.2.3","resolved":"https://registry.npmjs.org/widget/-/widget-1.2.3.tgz","integrity":checksum(1)});
    let mut lock = json!({"lockfileVersion":format,
        "packages":{"":{"name":"fixture","version":"1.2.3","dependencies":{"widget":"1.2.3"}},
            "node_modules/widget":current,
            "node_modules/unrelated":{"version":"1.2.3","resolved":"https://user:private-registry@packages.example.test/unrelated"}}});
    if format == 2 {
        lock["dependencies"] = json!({"widget":current})
    }
    format!("{}\n", serde_json::to_string_pretty(&lock).unwrap())
}

async fn fixture(root: &Path, lock: &str, python: &str) -> Result<(Deployment, Value)> {
    let origin = root.join("origin.git");
    let app = origin.join("app");
    fs::create_dir_all(&app)?;
    git_cmd(&origin, &["init", "--quiet", "-b", "main"]);
    fs::write(app.join(PYTHON), python)?;
    fs::write(app.join(MANIFEST), PACKAGE)?;
    fs::write(app.join(LOCK), lock)?;
    fs::write(origin.join("config-no-export"), "private-file")?;
    fs::write(origin.join(".gitattributes"), "app/* filter=example\n")?;
    fs::write(origin.join(".gitconfig"), "[core]\n\thooksPath = hooks\n")?;
    fs::create_dir(origin.join("hooks"))?;
    fs::write(origin.join("hooks/pre-push"), "#!/bin/sh\nexit 1\n")?;
    git_cmd(&origin, &["add", "."]);
    git_cmd(&origin, &["commit", "--quiet", "-m", "fixture"]);
    let revision = git_cmd(&origin, &["rev-parse", "HEAD"]).trim().to_owned();
    let access=connections::manage(root,"save",&json!({
        "kind":"git","scope":"project","provider":"gitea","target":REPO,"base":"https://git.example.test/prefix/",
        "project":"app","login":"reader","secret":"private-read"
    })).await?;
    let item = Deployment {
        config: serde_json::from_value(
            json!({"project":"app","instance":"prod","method":"systemd",
            "directory":"app","repo":REPO,"branch":"main","source":"app.sh","connections":{"git":access["id"]}}),
        )?,
        runtime: Runtime {
            release: "active".into(),
            running: true,
            revision: revision.clone(),
            ..Runtime::default()
        },
    };
    fs::create_dir_all(runtime::control_dir(root, &item))?;
    fs::write(
        runtime::state_dir(root, "app:prod").join("active.json"),
        serde_json::to_vec(&item)?,
    )?;
    fs::write(
        runtime::control_dir(root, &item).join("components.json"),
        serde_json::to_vec(&json!({
            "revision":revision,"report":{"components":[
                {"ecosystem":"pypi","source":PYTHON,"name":"sample","version":"1.0.1"},
                {"ecosystem":"npm","source":LOCK,"name":"widget","version":"1.2.3"}
            ]}
        }))?,
    )?;
    let query = json!({"id":"app:prod","release":"active","artifact":revision,"base":"main",
        "changes":[{"source":PYTHON,"name":"sample","version":"1.0.1","target":"2.0.0"}]});
    Ok((item, query))
}

fn confirm(query: &Value, review: &Value) -> Value {
    let mut write = query.clone();
    write["approval"] = review["approval"].clone();
    write["confirm"] = json!(true);
    write["write"] = json!({"login":"writer","token":"private-write"});
    write
}

fn public_change() -> Value {
    json!({"source":LOCK,"name":"widget","version":"1.2.3","target":"1.2.4"})
}

fn registry_reply() -> Value {
    json!({"name":"widget","version":"1.2.4","dist":{
        "integrity":checksum(2),"tarball":"https://registry.npmjs.org/widget/-/widget-1.2.4.tgz"}})
}

async fn registry(response: Value) -> Result<tokio::task::JoinHandle<()>> {
    use axum::{Json, Router, routing::get};
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    files::TEST_REGISTRY.set(socket.local_addr()?.port());
    let app = Router::new().route(
        "/widget/1.2.4",
        get(move |headers: axum::http::HeaderMap| async move {
            assert!(!headers.contains_key("authorization"));
            assert!(!headers.contains_key("cookie"));
            Json(response)
        }),
    );
    Ok(tokio::spawn(async move {
        axum::serve(socket, app).await.unwrap()
    }))
}

#[tokio::test]
async fn separate_ref_only_fresh_blobs_no_script_or_secret_in_preview() -> Result<()> {
    let server = registry(registry_reply()).await?;
    for format in [2, 3] {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let origin = root.join("origin.git");
        let (item, mut query) = fixture(root, &package_lock(format), REQUIREMENTS).await?;
        query["changes"]
            .as_array_mut()
            .unwrap()
            .push(public_change());
        assert!(executor(root, false, query.clone()).await.is_err());
        query["public_npm"] = json!(true);
        let preview = executor(root, false, query.clone()).await?;
        assert!(!preview.to_string().contains("private-"));
        assert_eq!(
            preview["approval"]["files"],
            json!([
                "app/requirements.txt",
                "app/package.json",
                "app/package-lock.json"
            ])
        );
        assert_eq!(
            preview["diff"][2]["lines"].as_array().unwrap().len(),
            if format == 2 { 7 } else { 4 }
        );
        let branch = preview["approval"]["branch"].as_str().unwrap();
        assert!(reserved(branch));
        assert_eq!(
            preview["compare"],
            format!("https://git.example.test/prefix/team/demo/compare/main...{branch}")
        );
        assert_eq!(
            git_cmd(&origin, &["branch", "--format=%(refname:short)"]),
            "main\n"
        );
        let write = confirm(&query, &preview);
        let mut modified = write.clone();
        modified["write"]["token"] = json!("private-read");
        assert!(executor(root, true, modified).await.is_err());
        let reply = executor(root, true, write.clone()).await?;
        assert!(reply["verified"] == true && reply["base_current"] == true);
        assert!(!reply.to_string().contains("private-"));
        assert_eq!(
            reply["commit"],
            git_cmd(&origin, &["rev-parse", branch]).trim()
        );
        assert_eq!(
            git_cmd(&origin, &["rev-parse", &format!("{branch}^")]).trim(),
            item.runtime.revision
        );
        let show = |file: &str| git_cmd(&origin, &["show", &format!("{branch}:app/{file}")]);
        assert_eq!(
            show(PYTHON),
            REQUIREMENTS.replace("sample==1.0.1", "sample==2.0.0")
        );
        assert_eq!(
            show(MANIFEST),
            PACKAGE.replace("\"widget\": \"1.2.3\"", "\"widget\": \"1.2.4\"")
        );
        let mut expected: Value = serde_json::from_str(&package_lock(format))?;
        let target = json!({"version":"1.2.4","resolved":"https://registry.npmjs.org/widget/-/widget-1.2.4.tgz","integrity":checksum(2)});
        expected["packages"][""]["dependencies"]["widget"] = json!("1.2.4");
        expected["packages"]["node_modules/widget"] = target.clone();
        if format == 2 {
            expected["dependencies"]["widget"] = target
        }
        assert_eq!(
            show(LOCK),
            format!("{}\n", serde_json::to_string_pretty(&expected)?)
        );
        assert_eq!(
            git_cmd(&origin, &["diff", "--name-only", "main", branch]),
            "app/package-lock.json\napp/package.json\napp/requirements.txt\n"
        );
        assert_eq!(
            git_cmd(&origin, &["rev-parse", "HEAD"]).trim(),
            item.runtime.revision
        );
        assert_eq!(git_cmd(&origin, &["status", "--short"]), "");
        assert!(runtime::active(root, "app:prod")?.runtime == item.runtime);
        assert!(executor(root, true, write).await.is_err());
        assert_eq!(
            git_cmd(&origin, &["branch", "--format=%(refname:short)"])
                .lines()
                .count(),
            2
        );
    }
    server.abort();
    Ok(())
}

#[tokio::test]
async fn rejects_changed_review_base_and_branch_collision_before_writing() -> Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path();
    let origin = root.join("origin.git");
    let (_, query) = fixture(root, &package_lock(3), REQUIREMENTS).await?;
    let checked = executor(root, false, query.clone()).await?;
    let actual = confirm(&query, &checked);
    for (field, val) in [
        ("repo", json!("https://other.invalid/app.git")),
        ("files", json!(["other"])),
        ("plan", json!("changed")),
        ("branch", json!("main")),
    ] {
        let mut copy = actual.clone();
        copy["approval"][field] = val;
        assert!(executor(root, true, copy).await.is_err());
    }
    for (field, val) in [
        ("release", "old"),
        ("base", "other"),
        ("artifact", &"1".repeat(40)),
    ] {
        let mut copy = actual.clone();
        copy[field] = json!(val);
        assert!(executor(root, true, copy).await.is_err());
    }
    let mut changed = actual.clone();
    changed["changes"][0]["target"] = json!("2.1.0");
    assert!(executor(root, true, changed).await.is_err());
    let branch = checked["approval"]["branch"].as_str().unwrap();
    git_cmd(&origin, &["branch", branch]);
    assert!(executor(root, true, actual.clone()).await.is_err());
    assert_eq!(
        git_cmd(&origin, &["rev-parse", branch]).trim(),
        query["artifact"]
    );
    git_cmd(
        &origin,
        &["commit", "--allow-empty", "--quiet", "-m", "updated source"],
    );
    let mut next = actual;
    next["changes"][0]["target"] = json!("3.2.1");
    assert!(
        executor(root, true, next)
            .await
            .unwrap_err()
            .to_string()
            .contains("установленный коммит")
    );
    assert_eq!(
        git_cmd(&origin, &["rev-parse", branch]).trim(),
        query["artifact"]
    );
    Ok(())
}

#[tokio::test]
async fn stale_metadata_private_archive_and_graph_changes_are_rejected() -> Result<()> {
    for insecure in ["[]", "{\"packages\":{},\"packages\":{}}"] {
        let home = tempfile::tempdir()?;
        let (_, mut query) = fixture(home.path(), insecure, REQUIREMENTS).await?;
        query["changes"] = json!([public_change()]);
        query["public_npm"] = json!(true);
        assert!(
            executor(home.path(), false, query)
                .await
                .unwrap_err()
                .to_string()
                .contains("корректный npm")
        );
    }
    let mut invalid: Value = serde_json::from_str(&package_lock(3))?;
    invalid["packages"]["node_modules/widget"]["resolved"] =
        json!("https://test:private-source@registry.invalid/pkg.tgz");
    let mut dependent: Value = serde_json::from_str(&package_lock(3))?;
    dependent["packages"]["node_modules/unrelated"]["dependencies"] = json!({"widget":"~1.2.3"});
    for lock in [
        invalid.to_string(),
        dependent.to_string(),
        package_lock(3).replace("\"widget\": \"1.2.3\"", "\"widget\": \"^1.2.3\""),
        package_lock(1),
    ] {
        let home = tempfile::tempdir()?;
        let (_, mut query) = fixture(home.path(), &lock, REQUIREMENTS).await?;
        query["changes"] = json!([public_change()]);
        query["public_npm"] = json!(true);
        let reason = executor(home.path(), false, query)
            .await
            .unwrap_err()
            .to_string();
        assert!(!reason.contains("private-") && !reason.contains("связаться"));
    }
    let home = tempfile::tempdir()?;
    let (_, mut query) = fixture(home.path(), &package_lock(3), REQUIREMENTS).await?;
    query["changes"] = json!([public_change()]);
    query["public_npm"] = json!(true);
    let server = registry(registry_reply()).await?;
    let preview = executor(home.path(), false, query.clone()).await?;
    server.abort();
    let mut tar = registry_reply();
    tar["dist"]["tarball"] = json!("https://example.test/untrusted");
    let mut changed = registry_reply();
    changed["dist"]["integrity"] = json!(checksum(9));
    let mut graph = registry_reply();
    graph["dependencies"] = json!({"new":"1.0.0"});
    let mut install = registry_reply();
    install["scripts"] = json!({"postinstall":"private-install"});
    for response in [tar, changed, graph, install] {
        let server = registry(response).await?;
        let err = executor(home.path(), true, confirm(&query, &preview))
            .await
            .unwrap_err();
        assert!(!err.to_string().contains("private-"));
        server.abort();
    }
    assert_eq!(
        git_cmd(
            &home.path().join("origin.git"),
            &["branch", "--format=%(refname:short)"]
        ),
        "main\n"
    );
    Ok(())
}

#[tokio::test]
async fn unsupported_requirements_and_ambiguous_names_do_not_leak_lines() -> Result<()> {
    for line in [
        "sample==1.0.1 ; python_version == '3.11'",
        "sample==1.0.1 --hash=private-hash",
        "sample==1.0.1\nSAMPLE==1.0.1",
        "sample==1.0.1\n-r private-source",
        "sample==1.0.1 \\\n   --hash=private-hash",
        "sample==1.*",
        "sample @ https://private-url.invalid/",
    ] {
        let home = tempfile::tempdir()?;
        let (_, query) = fixture(home.path(), "{}", line).await?;
        let err = executor(home.path(), false, query).await.unwrap_err();
        assert!(!err.to_string().contains("private-"));
    }
    Ok(())
}

#[tokio::test]
async fn github_deploy_key_reads_only_and_push_uses_the_reviewed_web_origin() -> Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path();
    let (mut item, query) = fixture(root, &package_lock(3), REQUIREMENTS).await?;
    let ssh = "ssh://git@github.com/team/demo.git";
    let saved = connections::manage(
        root,
        "save",
        &json!({
            "kind":"git","scope":"project","provider":"github","target":ssh,"project":"app",
            "generate":true,"defer_host":true
        }),
    )
    .await?;
    item.config.repo = ssh.into();
    item.config.connections.git = saved["id"].as_str().unwrap().into();
    fs::write(
        runtime::state_dir(root, "app:prod").join("active.json"),
        serde_json::to_vec(&item)?,
    )?;
    assert!(connections::git::installation(ssh, None).is_err());
    let preview = executor(root, false, query.clone()).await?;
    assert_eq!(
        preview["approval"]["repo"],
        "https://github.com/team/demo.git"
    );
    assert_eq!(preview["provider"], "github");
    let mut bad = confirm(&query, &preview);
    bad["approval"]["repo"] = json!("https://github.com/other/demo.git");
    assert!(executor(root, true, bad).await.is_err());
    let saved_change = executor(root, true, confirm(&query, &preview)).await?;
    assert_eq!(saved_change["verified"], true);
    assert_eq!(
        git_cmd(&root.join("origin.git"), &["rev-parse", "main"]).trim(),
        item.runtime.revision
    );
    assert_eq!(runtime::active(root, "app:prod")?.config.repo, ssh);
    Ok(())
}

#[test]
fn creates_provider_links_only_for_the_deployment_origin() -> Result<()> {
    let approval = Approval {
        repo: REPO.into(),
        files: vec![PYTHON.into()],
        branch: format!("{PREFIX}{}", "1".repeat(20)),
        plan: "plan".into(),
    };
    assert!(git::compare(&approval, "github", "feature/one").ends_with("?expand=1"));
    assert!(
        git::compare(&approval, "gitlab", "main").contains("merge_request%5Btarget_branch%5D=main")
    );
    assert!(
        git::compare(&approval, "forgejo", "main").contains("/prefix/team/demo/compare/main...")
    );
    assert!(git::compare(&approval, "other", "main").is_empty());
    assert_eq!(
        connections::git::installation("https://github.com/acme/demo.git", None)?.0,
        "github"
    );
    assert_eq!(
        connections::git::branch_url("ssh://git@github.com:22/team/demo.git")?,
        "https://github.com/team/demo.git"
    );
    for invalid in [
        "ssh://git@github.com.evil.example/team/demo.git",
        "ssh://git@github.com:2222/team/demo.git",
        "ssh://git@github.com/team/deep/demo.git",
        "ssh://git@internal.example/team/demo.git",
    ] {
        assert!(connections::git::branch_url(invalid).is_err());
    }
    for invalid in [
        "https://a:b@git.test/team/name",
        "ssh://git@git.test/name",
        "https://git.test/team/../repo",
        "https://git.test/team/a?token=x",
    ] {
        assert!(connections::git::installation(invalid, None).is_err());
    }
    Ok(())
}
