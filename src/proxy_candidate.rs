//! Both engines use a disposable systemd unit with a separate user, storage
//! and a hard lifetime limit, even if the initiating broker is killed.
use crate::broker::{output, program};
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

pub(crate) fn runtime() -> PathBuf {
    Path::new("/run").join(format!(
        "arivo-check-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    ))
}

pub(crate) async fn run(
    dir: &Path,
    source: &Path,
    mount: &str,
    command: &[&str],
    confirm: impl Future<Output = Result<()>>,
) -> Result<()> {
    let name = dir
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or(crate::language::Msg("server.gateway.check_service"))?;
    ensure!(
        dir.parent() == Some(Path::new("/run"))
            && name.starts_with("arivo-check-")
            && !source.is_symlink()
            && source.try_exists()?
            && !dir.is_symlink()
            && !dir.try_exists()?,
        crate::language::Msg("server.gateway.check_dir")
    );
    let unit = format!("{name}.service");
    output(
        program("/usr/bin/systemd-run")
            .args([
                "--quiet",
                "--collect",
                "--service-type=exec",
                "--unit",
                &unit,
                "-p",
                "DynamicUser=yes",
                "-p",
                "NoNewPrivileges=yes",
                "-p",
                "CapabilityBoundingSet=",
                "-p",
                "ProtectSystem=strict",
                "-p",
                "ProtectHome=yes",
                "-p",
                "PrivateTmp=yes",
                "-p",
                "PrivateDevices=yes",
                "-p",
                "IPAddressDeny=any",
                "-p",
                "IPAddressAllow=localhost",
                "-p",
                "RuntimeMaxSec=45",
                "-p",
                "RuntimeDirectoryMode=0700",
                "-p",
                &format!("RuntimeDirectory={name}"),
                "-p",
                &format!(
                    "BindReadOnlyPaths={}:{}",
                    source.display(),
                    dir.join(mount).display()
                ),
                &format!("--setenv=HOME={}", dir.display()),
            ])
            .args(command),
        15,
        2048,
    )
    .await
    .map_err(|e| crate::language::Msg("server.gateway.check_start").because(e))?;
    let result = confirm.await;
    let stopped = output(
        program("/usr/bin/systemctl").args(["stop", &unit]),
        20,
        2048,
    )
    .await;
    result?;
    stopped.map_err(|e| crate::language::Msg("server.gateway.check_stop").because(e))?;
    Ok(())
}
