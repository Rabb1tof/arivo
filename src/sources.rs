//! Controller-only file picker. Walk one component per descriptor so a renamed
//! directory or symlink cannot turn a lookup into a read outside the source root.
use crate::{compose::Plan, deploy::Method, runtime::SOURCES, util::safe_file};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
};

fn pinned(dir: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

pub(crate) fn open(root: &Path, relative: &str, file: bool) -> Result<File> {
    if !relative.is_empty() || file {
        safe_file(relative)?;
    }
    let mut parent = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(root)
        .map_err(|e| crate::language::Msg("server.apps.sources").because(e))?;
    let mut parts = relative.split('/').filter(|s| !s.is_empty()).peekable();
    while let Some(part) = parts.next() {
        let leaf = file && parts.peek().is_none();
        let flags = if leaf {
            libc::O_NONBLOCK
        } else {
            libc::O_DIRECTORY
        };
        parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | flags)
            .open(pinned(&parent).join(part))
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => {
                    anyhow::anyhow!(crate::language::Text{key:"server.checks.relative",args:serde_json::json!({"relative": relative.to_string(),"root": (root.display()).to_string()})})
                }
                std::io::ErrorKind::PermissionDenied => {
                    anyhow::anyhow!(crate::language::Text{key:"server.checks.access",args:serde_json::json!({"relative": relative.to_string()})})
                }
                _ => anyhow::anyhow!(
                    crate::language::Text{key:"server.checks.source",args:serde_json::json!({"relative": relative.to_string()})}
                ),
            })?;
        if leaf {
            ensure!(
                parent.metadata()?.is_file(),
                crate::language::Msg("server.apps.regular_file")
            );
        }
    }
    Ok(parent)
}

pub fn read_compose(relative: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open(Path::new(SOURCES), relative, true)?
        .take(256 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 256 * 1024,
        crate::language::Msg("server.deploy.compose_size")
    );
    Ok(bytes)
}

pub fn check_binary(relative: &str) -> Result<()> {
    let file = open(Path::new(SOURCES), relative, true)?;
    ensure!(
        file.metadata()?.len() > 0,
        crate::language::Msg("server.apps.empty")
    );
    Ok(())
}

pub fn check_builds(root: &Path, plan: &Plan) -> Result<()> {
    for (_, context, dockerfile) in &plan.builds {
        let path = if context == "." || context.is_empty() {
            dockerfile.clone()
        } else {
            format!("{context}/{dockerfile}")
        };
        open(root, &path, true).map_err(|error| {
            crate::language::Text {
                key: "server.service_action.compose",
                args: json!({"path":path}),
            }
            .because(error)
        })?;
    }
    Ok(())
}

pub fn list(relative: &str, method: Method) -> Result<Value> {
    list_at(Path::new(SOURCES), relative, method)
}

fn list_at(root: &Path, relative: &str, method: Method) -> Result<Value> {
    ensure!(
        method != Method::Docker,
        crate::language::Msg("server.apps.no_file")
    );
    ensure!(
        !relative.split('/').any(|p| p.starts_with('.')),
        crate::language::Msg("server.apps.hidden")
    );
    let dir = open(root, relative, false)?;
    let mut rows = vec![];
    let mut truncated = false;
    for (count, entry) in fs::read_dir(pinned(&dir))?.enumerate() {
        if count >= 4096 || rows.len() == 250 {
            truncated = true;
            break;
        }
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = if relative.is_empty() {
            name.clone()
        } else {
            format!("{relative}/{name}")
        };
        if name.starts_with('.') || safe_file(&path).is_err() {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir()
            || (kind.is_file()
                && (method == Method::Systemd || name.ends_with(".yml") || name.ends_with(".yaml")))
        {
            rows.push((!kind.is_dir(), name));
        }
    }
    rows.sort_unstable();
    let entries = rows
        .into_iter()
        .map(|(file, name)| json!({"file":file, "name":name}))
        .collect::<Vec<_>>();
    Ok(json!({"entries": entries, "truncated": truncated}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn picker_is_bounded_and_never_opens_links_or_hidden_folders() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path();
        fs::create_dir(base.join("shop"))?;
        fs::create_dir(base.join(".keys"))?;
        fs::write(base.join("shop/compose.yaml"), b"services: {}")?;
        fs::write(base.join("shop/.env"), b"hidden")?;
        fs::write(base.join("shop/app"), b"binary")?;
        symlink("shop", base.join("alias"))?;
        symlink("compose.yaml", base.join("shop/other.yaml"))?;
        assert_eq!(
            list_at(base, "", Method::Compose)?["entries"],
            json!([{"name":"shop","file":false}])
        );
        assert_eq!(
            list_at(base, "shop", Method::Compose)?["entries"],
            json!([{"name":"compose.yaml","file":true}])
        );
        assert_eq!(
            list_at(base, "shop", Method::Systemd)?["entries"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        for dir in ["alias", ".keys", "../", "/etc", "shop/..", "shop/app"] {
            assert!(list_at(base, dir, Method::Compose).is_err());
        }
        for file in [
            "alias/compose.yaml",
            "shop/other.yaml",
            "shop",
            "shop/missing",
        ] {
            assert!(open(base, file, true).is_err());
        }
        assert!(open(base, "shop/app", true).is_ok());
        Ok(())
    }

    #[test]
    fn builds_require_files_next_to_the_recipe() -> Result<()> {
        let cfg = serde_json::from_value(
            json!({"project":"a","instance":"prod","method":"compose","source":"compose.yaml"}),
        )?;
        let plan =
            crate::compose::plan(b"services:\n  web:\n    build: backend\n", &cfg, "preview")?;
        let temp = tempfile::tempdir()?;
        let error = check_builds(temp.path(), &plan).unwrap_err();
        let display = crate::problem::presentation(&error).unwrap();
        assert_eq!(display.key, "server.service_action.compose");
        for tag in ["en", "ru", "de"] {
            let line = display.render(crate::language::resolve("panel", tag));
            assert!(
                line.contains("backend/Dockerfile")
                    && !line.contains(temp.path().to_str().unwrap())
            );
        }
        fs::create_dir(temp.path().join("backend"))?;
        fs::write(temp.path().join("backend/Dockerfile"), b"FROM scratch")?;
        check_builds(temp.path(), &plan)
    }
}
