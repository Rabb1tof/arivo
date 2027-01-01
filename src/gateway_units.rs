//! Explicit service state for managed gateway operations. systemctl is-active
//! and is-enabled both return nonzero for several unrelated conditions.
use super::{CADDY, output, program};
use anyhow::{Result, bail, ensure};
use std::path::Path;

pub(crate) const TIMER: &str = "arivo-gateway-renew.timer";
const RENEW: &str = "arivo-gateway-renew.service";

#[cfg(test)]
tokio::task_local! {pub(crate) static FIXTURE: std::path::PathBuf;}

#[cfg(test)]
pub(crate) const SCRIPT: &str = r#"set -eu
cd "$FIXTURE"
echo "$*" >> calls
for unit do :; done
case "$1" in
  show)
    echo LoadState=loaded
    echo "FragmentPath=/etc/systemd/system/$unit"
    if [ -e "$unit.active" ]; then echo ActiveState=active; echo MainPID=123; else echo ActiveState=inactive; echo MainPID=0; fi
    if [ "$unit" = arivo-gateway-renew.service ]; then echo UnitFileState=static
    elif [ -e "$unit.enabled" ]; then echo UnitFileState=enabled
    else echo UnitFileState=disabled; fi
    if [ -e "$unit.stale" ]; then echo NeedDaemonReload=yes; else echo NeedDaemonReload=no; fi ;;
  daemon-reload)
    if [ -e fail-reload ]; then rm fail-reload; exit 1; fi
    rm -f arivo-gateway-renew.service.stale ;;
  enable)
    if [ -e fail-enable ]; then rm fail-enable; exit 1; fi
    if [ -e skip-enable ]; then rm skip-enable; exit 0; fi
    touch "$unit.enabled"
    if [ "$2" = --now ]; then touch "$unit.active"; fi ;;
  stop) rm -f "$unit.active" published admin.sock ;;
  disable)
    if [ -e fail-disable ]; then rm fail-disable; exit 1; fi
    rm -f "$unit.enabled"
    if [ "$2" = --now ]; then rm -f "$unit.active" published admin.sock; fi ;;
  reload-or-restart|restart)
    cp Caddyfile published
    touch "$unit.active" admin.sock
    if [ -e fail-start ]; then rm fail-start; exit 1; fi ;;
  *) exit 2 ;;
esac
"#;

pub(crate) async fn control(args: &[&str]) -> Result<String> {
    #[cfg(test)]
    let mut command = FIXTURE
        .try_with(|dir| {
            let mut cmd = program("/bin/sh");
            cmd.arg(dir.join("systemctl.sh")).env("FIXTURE", dir);
            cmd
        })
        .unwrap_or_else(|_| program("/usr/bin/systemctl"));
    #[cfg(not(test))]
    let mut command = program("/usr/bin/systemctl");
    let bytes = output(command.args(args), 45, 16 * 1024).await?;
    Ok(String::from_utf8(bytes)?)
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) struct State {
    pub active: bool,
    pub enabled: bool,
    pub stale: bool,
}

impl State {
    pub(crate) fn ready(self) -> bool {
        self.active && self.enabled && !self.stale
    }
}

async fn inspect(unit: &str) -> Result<State> {
    let report = control(&[
        "show",
        "--no-pager",
        "--property=LoadState,ActiveState,UnitFileState,MainPID,FragmentPath,NeedDaemonReload",
        "--",
        unit,
    ])
    .await?;
    let property = |name| {
        report
            .lines()
            .filter_map(|s| s.split_once('='))
            .find_map(|(k, value)| (k == name).then_some(value))
    };
    let path = format!("/etc/systemd/system/{unit}");
    ensure!(
        property("LoadState") == Some("loaded") && property("FragmentPath") == Some(path.as_str()),
        crate::language::Text {
            key: "server.checks.unit_file",
            args: serde_json::json!({"unit": unit.to_string()})
        }
    );
    let active = match property("ActiveState") {
        Some("active") => true,
        Some("inactive" | "failed") => false,
        Some("activating" | "deactivating") if unit == RENEW => false,
        _ => bail!(crate::language::Text {
            key: "server.checks.unit_state",
            args: serde_json::json!({"unit": unit.to_string()})
        }),
    };
    let enabled = match property("UnitFileState") {
        Some("enabled") => true,
        Some("disabled") => false,
        Some("static") if unit == RENEW => false,
        _ => bail!(crate::language::Text {
            key: "server.checks.unit_mode",
            args: serde_json::json!({"unit": unit.to_string()})
        }),
    };
    if unit == CADDY {
        let pid: u32 = property("MainPID")
            .ok_or(crate::language::Msg("server.gateway.caddy_process"))?
            .parse()
            .map_err(|e| crate::language::Msg("server.gateway.caddy_process").because(e))?;
        ensure!(
            active == (pid != 0),
            crate::language::Msg("server.gateway.caddy_state")
        );
    }
    let stale = match property("NeedDaemonReload") {
        Some("yes") => true,
        Some("no") => false,
        _ => bail!(crate::language::Text {
            key: "server.checks.unit_current",
            args: serde_json::json!({"unit": unit.to_string()})
        }),
    };
    Ok(State {
        active,
        enabled,
        stale,
    })
}

pub(crate) async fn caddy() -> Result<State> {
    inspect(CADDY).await
}

pub(crate) async fn stop_caddy() -> Result<()> {
    // A previous attempt can have failed halfway through disable --now.
    // Reconcile both halves even when the first reply was lost.
    if control(&["disable", "--now", CADDY]).await.is_err() {
        let stopped = control(&["stop", CADDY]).await;
        control(&["disable", CADDY])
            .await
            .map_err(|e| crate::language::Msg("server.gateway.caddy_autostart").because(e))?;
        stopped.map_err(|e| crate::language::Msg("server.gateway.caddy_stopped").because(e))?;
    }
    let actual = caddy().await?;
    #[cfg(test)]
    let socket = FIXTURE
        .try_with(|dir| dir.join("admin.sock"))
        .unwrap_or_else(|_| Path::new("/run/arivo-caddy/admin.sock").into());
    #[cfg(not(test))]
    let socket = Path::new("/run/arivo-caddy/admin.sock");
    ensure!(
        !actual.active && !actual.enabled && !socket.try_exists()?,
        crate::language::Msg("server.gateway.caddy_off")
    );
    Ok(())
}

pub(crate) async fn renewal_ready() -> Result<bool> {
    Ok(inspect(TIMER).await?.ready() && !inspect(RENEW).await?.stale)
}
