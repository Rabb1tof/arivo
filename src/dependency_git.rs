//! Git plumbing only. No checkout, filters, submodules, build commands, or
//! project hooks. Production commands use the same sandbox as Git discovery.
use super::{Approval, Patch, Request};
use crate::connections::Credential;
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{io::Write, os::unix::fs::PermissionsExt, path::Path};

pub(super) fn compare(approval: &Approval, provider: &str, base: &str) -> String {
    let repo = approval.repo.trim_end_matches('/').trim_end_matches(".git");
    let branch = &approval.branch;
    match provider {
        "github" => format!("{repo}/compare/{base}...{branch}?expand=1"),
        "gitlab" => format!(
            "{repo}/-/merge_requests/new?merge_request%5Bsource_branch%5D={branch}&merge_request%5Btarget_branch%5D={base}"
        ),
        "gitea" | "forgejo" => format!("{repo}/compare/{base}...{branch}"),
        _ => String::new(),
    }
}

pub(super) struct Repository<'a> {
    dir: tempfile::TempDir,
    repo: &'a str,
    read: Option<&'a Credential>,
    #[cfg(test)]
    root: &'a Path,
}

impl<'a> Repository<'a> {
    pub(super) async fn open(
        _root: &'a Path,
        repo: &'a str,
        read: Option<&'a Credential>,
        request: &Request,
    ) -> Result<Self> {
        let current = Self {
            #[cfg(not(test))]
            dir: crate::runtime::reader_workspace("deps-").await?,
            #[cfg(test)]
            dir: tempfile::tempdir()?,
            #[cfg(test)]
            root: _root,
            repo,
            read,
        };
        let format = if request.artifact.len() == 64 {
            "--object-format=sha256"
        } else {
            "--object-format=sha1"
        };
        current
            .run(&["init", "--quiet", "--bare", "--template=", format], None)
            .await?;
        current
            .run(
                &[
                    "fetch",
                    "--depth=1",
                    "--no-tags",
                    "--no-recurse-submodules",
                    "--",
                    repo,
                    &format!("refs/heads/{}", request.base),
                ],
                read,
            )
            .await?;
        let head = current
            .run(&["rev-parse", "--verify", "FETCH_HEAD^{commit}"], None)
            .await?;
        ensure!(
            head.trim() == request.artifact,
            crate::language::Msg("server.apps.installed_ref")
        );
        Ok(current)
    }

    async fn run(&self, args: &[&str], _access: Option<&Credential>) -> Result<String> {
        let mut fixed = vec![
            "--literal-pathspecs",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "transfer.fsckObjects=true",
            "-c",
            "submodule.recurse=false",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            "-c",
            "http.followRedirects=false",
            "-c",
            "push.followTags=false",
        ];
        fixed.extend_from_slice(args);
        #[cfg(not(test))]
        let raw =
            crate::runtime::git_job("arivo-reader", self.dir.path(), &fixed, 90, _access).await?;
        #[cfg(test)]
        let raw = {
            // Exercise the real plumbing without contacting a network service
            // or requiring an installed systemd. Only this fixture is reachable.
            let mut cmd = crate::broker::program("/usr/bin/git");
            let target = if args.first() == Some(&"push") {
                crate::connections::git::branch_url(self.repo)?
            } else {
                self.repo.to_owned()
            };
            cmd.current_dir(self.dir.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_ALLOW_PROTOCOL", "file")
                .env("GIT_TERMINAL_PROMPT", "0")
                .arg("-c")
                .arg(format!(
                    "url.file://{}/origin.git.insteadOf={}",
                    self.root.display(),
                    target
                ))
                .args(&fixed);
            crate::connections::checked_output(&mut cmd, 12, true).await?
        };
        String::from_utf8(raw).map_err(|e| crate::language::Msg("server.apps.encoding").because(e))
    }

    pub(super) async fn conflicts(&self, paths: &[String]) -> Result<bool> {
        let mut args = vec!["ls-tree", "-z", "FETCH_HEAD", "--"];
        args.extend(paths.iter().map(String::as_str));
        Ok(!self.run(&args, None).await?.is_empty())
    }

    pub(super) async fn file(&self, path: &str) -> Result<Option<String>> {
        let row = self
            .run(&["ls-tree", "-z", "FETCH_HEAD", "--", path], None)
            .await?;
        if row.is_empty() {
            return Ok(None);
        }
        let oid = row
            .strip_prefix("100644 blob ")
            .and_then(|s| s.strip_suffix(&format!("\t{path}\0")))
            .filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or(crate::language::Msg("server.apps.regular_files"))?;
        let size = self.run(&["cat-file", "-s", oid], None).await?;
        ensure!(
            size.trim().parse::<usize>()? <= super::MAX_FILE,
            crate::language::Msg("server.apps.edit_size")
        );
        Ok(Some(self.run(&["cat-file", "blob", oid], None).await?))
    }

    async fn heads(&self, request: &Request, branch: &str) -> Result<(bool, Option<String>)> {
        let base = format!("refs/heads/{}", request.base);
        let target = format!("refs/heads/{branch}");
        let raw = self
            .run(
                &["ls-remote", "--refs", "--", self.repo, &base, &target],
                self.read,
            )
            .await?;
        let mut found = false;
        let mut destination = None;
        for row in raw.lines() {
            let (sha, name) = row
                .split_once('\t')
                .ok_or(crate::language::Msg("server.apps.branches"))?;
            if name == base {
                found = sha == request.artifact
            }
            if name == target {
                destination = Some(sha.to_owned())
            }
        }
        Ok((found, destination))
    }

    pub(super) async fn available(&self, request: &Request, branch: &str) -> Result<()> {
        let (current, destination) = self.heads(request, branch).await?;
        ensure!(current, crate::language::Msg("server.apps.source_changed"));
        ensure!(
            destination.is_none(),
            crate::language::Text {
                key: "server.checks.branch",
                args: serde_json::json!({"branch": branch.to_string()})
            }
        );
        Ok(())
    }

    pub(super) async fn commit(&self, request: &Request, patches: &[Patch]) -> Result<String> {
        self.run(&["read-tree", &request.artifact], None).await?;
        for patch in patches {
            let mut blob = tempfile::NamedTempFile::new_in(self.dir.path())?;
            blob.write_all(patch.content.as_bytes())?;
            // Only the reader can traverse this private 0700 working directory.
            blob.as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o644))?;
            let path = blob
                .path()
                .to_str()
                .ok_or(crate::language::Msg("server.apps.temp_file"))?;
            let sha = self
                .run(&["hash-object", "-w", "--no-filters", "--", path], None)
                .await?;
            self.run(
                &[
                    "update-index",
                    "--cacheinfo",
                    "100644",
                    sha.trim(),
                    &patch.path,
                ],
                None,
            )
            .await?;
        }
        let tree = self.run(&["write-tree"], None).await?;
        let result = self
            .run(
                &[
                    "-c",
                    "user.name=Arivo",
                    "-c",
                    "user.email=arivo@localhost.invalid",
                    "commit-tree",
                    tree.trim(),
                    "-p",
                    &request.artifact,
                    "-m",
                    "Update selected dependencies",
                ],
                None,
            )
            .await?;
        let commit = result.trim();
        ensure!(
            commit.len() == request.artifact.len() && commit.bytes().all(|c| c.is_ascii_hexdigit()),
            crate::language::Msg("server.apps.commit")
        );
        Ok(commit.into())
    }

    pub(super) async fn publish(
        &self,
        request: &Request,
        approval: &Approval,
        writer: &Credential,
        commit: &str,
    ) -> Result<Value> {
        self.available(request, &approval.branch).await?;
        let target = format!("refs/heads/{}", approval.branch);
        // The empty expected value is a compare-and-create guard even if a
        // competing push creates the branch after ls-remote. Never send a
        // refspec for the base or trust tracking refs/implicit push defaults.
        let attempted = self
            .run(
                &[
                    "push",
                    "--porcelain",
                    "--no-verify",
                    "--recurse-submodules=no",
                    &format!("--force-with-lease={target}:"),
                    "--",
                    &approval.repo,
                    &format!("{commit}:{target}"),
                ],
                Some(writer),
            )
            .await;
        // A dropped reply can still mean the server wrote the ref. Do not retry
        // automatically or modify/delete either ref to compensate.
        match self.heads(request, &approval.branch).await {
            Ok((current, Some(head))) if head == commit => Ok(json!({
                "branch":approval.branch,"commit":commit,"base_current":current,"verified":true
            })),
            Ok((_, None)) if attempted.is_err() => {
                bail!(crate::language::Msg("server.apps.git_write"))
            }
            _ => bail!(crate::language::Text {
                key: "server.checks.git_write",
                args: serde_json::json!({"branch": approval.branch.to_string(),"commit": commit.to_string()})
            }),
        }
    }
}
