//! A snapshot is independent of the live viewer. Limit the memory used by a
//! noisy process and fit the compressed response inside the agent/broker frame.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, write::GzEncoder};
use std::{collections::VecDeque, io::Write, os::fd::OwnedFd};

const MAX_LOG: usize = 4 * 1024 * 1024;
const MAX_BUILD: usize = 128 * 1024;
pub(crate) const OVERLAY_ERROR: &str = "Docker не может создать слой OverlayFS. Проверьте раздел /var/lib/containerd. Для вложенного Docker вынесите /var/lib/containerd и /var/lib/docker на отдельные тома.";
const BUILD_ERROR: &str = "Не удалось собрать Docker-образ. Скачайте журнал сборки.";
const DISK_ERROR: &str = "Для сборки Docker не хватает места или свободных inode. Проверьте диск.";
const FETCH_ERROR: &str =
    "Docker не смог загрузить базовый образ. Проверьте имя, тег, сеть и доступ к реестру.";

struct Capture {
    data: String,
    truncated: bool,
    success: bool,
    timeout: bool,
}

async fn capture(mut cmd: Command, seconds: u64, cap: usize) -> Result<Capture> {
    // One pipe preserves the relative order of stdout and stderr. Do not mix
    // byte fragments from two independently polled UTF-8 streams.
    let (reader, writer) = std::os::unix::net::UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    let mut reader = UnixStream::from_std(reader)?;
    let mut child = cmd
        .stdout(Stdio::from(OwnedFd::from(writer.try_clone()?)))
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .kill_on_drop(true)
        .spawn()
        .context(crate::language::Msg("server.ops.command_missing"))?;
    drop(cmd);
    let mut data = VecDeque::new();
    let mut truncated = false;
    let read = async {
        let mut buf = [0u8; 16384];
        loop {
            let n = reader.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            if data.len() + n > cap {
                let drop_count = (data.len() + n - cap).min(data.len());
                data.drain(..drop_count);
                truncated = true;
            }
            data.extend(&buf[n.saturating_sub(cap)..n]);
        }
        child.wait().await
    };
    let status = tokio::time::timeout(Duration::from_secs(seconds), read).await;
    let timed_out = status.is_err();
    let success = match status {
        Ok(status) => status?.success(),
        Err(_) => {
            let _ = child.kill().await;
            false
        }
    };
    let bytes = data.make_contiguous();
    let start = if truncated {
        bytes
            .iter()
            .position(|&b| b == b'\n')
            .filter(|n| n + 1 < bytes.len())
            .map_or(0, |n| n + 1)
    } else {
        0
    };
    Ok(Capture {
        data: String::from_utf8_lossy(&bytes[start..]).into_owned(),
        truncated,
        success,
        timeout: timed_out,
    })
}

fn clean(text: &str, values: &[&str]) -> String {
    let mut output = String::new();
    let mut private = false;
    for line in text.lines() {
        let upper = line.to_ascii_uppercase();
        if upper.contains("-----BEGIN ") && upper.contains("PRIVATE KEY") {
            private = true;
        }
        let sensitive = private
            || [
                "AUTHORIZATION:",
                "BEARER ",
                "SET-COOKIE:",
                "COOKIE:",
                "PASSWORD",
                "PASSWD",
                "SECRET",
                "TOKEN",
                "PRIVATE KEY",
                "API_KEY",
                "API-KEY",
                "Код владельца",
                "setup-code --recover",
            ]
            .iter()
            .any(|needle| upper.contains(needle) || line.contains(needle))
            || line
                .split_once("://")
                .is_some_and(|(_, tail)| tail.split('/').next().is_some_and(|s| s.contains('@')))
            || values.iter().any(|v| !v.is_empty() && line.contains(v));
        if upper.contains("-----END ") && upper.contains("PRIVATE KEY") {
            private = false;
        }
        if sensitive {
            output.push_str("[Скрыто: возможные секретные данные]");
        } else {
            output.extend(line.chars().filter(|c| !c.is_control() || *c == '\t'));
        }
        output.push('\n');
    }
    output
}

fn build_reason(s: &str) -> &'static str {
    let text = s.to_ascii_lowercase();
    if text.contains("not supported as upperdir")
        || (text.contains("overlay")
            && text.contains("upperdir=")
            && (text.contains("invalid argument") || text.contains("operation not supported")))
    {
        OVERLAY_ERROR
    } else if text.contains("no space left on device") || text.contains("disk quota exceeded") {
        DISK_ERROR
    } else if text.contains("failed to resolve source metadata")
        || text.contains("pull access denied")
        || text.contains("failed to fetch anonymous token")
        || text.contains("toomanyrequests")
    {
        FETCH_ERROR
    } else {
        BUILD_ERROR
    }
}

pub(crate) fn build_message(s: &str) -> bool {
    matches!(s, OVERLAY_ERROR | DISK_ERROR | FETCH_ERROR | BUILD_ERROR)
}

// Keep diagnostics outside the strict ownership/manifest inventory. Older
// uninstallers must remain able to inspect the instance after a rollback.
fn build_file(root: &Path, instance: &str) -> PathBuf {
    root.join(format!(
        "{}.build.log",
        crate::runtime::workload_id(instance)
    ))
}

pub(crate) async fn build(cmd: Command, root: &Path, config: &crate::deploy::Config) -> Result<()> {
    let path = build_file(root, &config.id());
    let started = crate::now();
    let mut result = capture(cmd, 600, MAX_BUILD).await?;
    if result.timeout {
        result.data.push_str("\nПревышено время сборки (600 с).\n");
    }
    let reason = build_reason(&result.data);
    let sensitive = config.env.values().map(String::as_str).collect::<Vec<_>>();
    let output = clean(&result.data, &sensitive);
    let when = time::OffsetDateTime::from_unix_timestamp(started)
        .context(crate::language::Msg("server.deploy.time"))?;
    let header = format!(
        "Arivo · {} · Docker build · {} {:02}:{:02}:{:02} UTC\n{}\n{}",
        config.id(),
        when.date(),
        when.hour(),
        when.minute(),
        when.second(),
        if result.success {
            "Сборка завершена"
        } else {
            reason
        },
        if result.truncated {
            "[Начало вывода опущено]\n"
        } else {
            ""
        }
    );
    let text = format!("{header}{output}");
    // The host directory is root-owned. Only the most recent build is kept.
    write_atomic(&path, text, 0o600)?;
    // Only advertise the latest log after the redacted snapshot is durable.
    ensure!(result.success, crate::problem::BUILD_LOG.describe(reason));
    Ok(())
}

fn bundle(data: &str, lines: usize, mut partial: bool) -> Result<Value> {
    let mut start = data.len().saturating_sub(MAX_LOG);
    while !data.is_char_boundary(start) {
        start += 1;
    }
    partial |= start != 0;
    let mut text = &data[start..];
    if let Some((at, _)) = text
        .trim_end_matches('\n')
        .rmatch_indices('\n')
        .nth(lines - 1)
    {
        text = &text[at + 1..];
        partial = true;
    }
    loop {
        let mut output = GzEncoder::new(Vec::new(), Compression::fast());
        if partial {
            writeln!(output, "[Показан конец журнала. Ранние строки опущены.]")?;
        }
        output.write_all(text.as_bytes())?;
        let gzip = output.finish()?;
        if gzip.len() <= 700 * 1024 {
            return Ok(
                json!({"gzip":STANDARD.encode(gzip),"truncated":partial,"lines":text.lines().count()}),
            );
        }
        let mut skip = text.len() / 3;
        while !text.is_char_boundary(skip) {
            skip += 1;
        }
        text = &text[skip..];
        if let Some((_, tail)) = text.split_once('\n')
            && !tail.is_empty()
        {
            text = tail;
        }
        partial = true;
    }
}

// A bounded, non-following read does not consume any of the four live readers.
pub(super) async fn history(target: &str, from: i64, to: i64) -> Result<Value> {
    let id = target
        .strip_prefix("docker:")
        .ok_or(crate::language::Msg("server.deploy.select_container"))?;
    ensure!(
        crate::docker_inventory::valid_id(id)
            && from > 0
            && to > from
            && to - from <= 86400
            && to <= crate::now() + 3600,
        crate::language::Msg("server.deploy.log_period")
    );
    let mut cmd = program("/usr/bin/docker");
    cmd.args([
        "logs",
        "--timestamps",
        "--since",
        &from.to_string(),
        "--until",
        &to.to_string(),
        "--tail",
        "251",
        id,
    ]);
    let result = capture(cmd, 10, 96 * 1024).await?;
    ensure!(
        !result.timeout,
        crate::language::Msg("server.deploy.log_timeout")
    );
    ensure!(
        result.success,
        crate::language::Msg("server.deploy.docker_log")
    );
    let text = clean(&result.data, &[]);
    let count = text.lines().count();
    let lines = text
        .lines()
        .skip(count.saturating_sub(250))
        .collect::<Vec<_>>();
    Ok(json!({"from":from,"to":to,"lines":lines,"partial":result.truncated||count>250}))
}

pub(super) async fn export(root: &Path, target: &str, lines: u32) -> Result<Value> {
    ensure!(
        matches!(lines, 500 | 2000 | 10000),
        crate::language::Msg("server.deploy.log_amount")
    );
    if let Some(instance) = target.strip_prefix("build:") {
        let (project, id) = instance
            .split_once(':')
            .ok_or(crate::language::Msg("server.deploy.specify_instance"))?;
        ident(project)?;
        ident(id)?;
        let file = build_file(root, instance);
        let bytes = crate::runtime::read_limited(&file, MAX_LOG as u64)
            .context(crate::language::Msg("server.deploy.log_unavailable"))?;
        return bundle(&String::from_utf8_lossy(&bytes), lines as usize, false);
    }
    let snapshot = capture(log_source(target, Some(lines + 1))?, 15, MAX_LOG).await?;
    ensure!(
        !snapshot.timeout,
        crate::language::Msg("server.deploy.log_wait")
    );
    ensure!(
        snapshot.success,
        crate::language::Msg("server.deploy.log_failed")
    );
    bundle(
        &clean(&snapshot.data, &[]),
        lines as usize,
        snapshot.truncated,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::{io::Read, os::unix::fs::PermissionsExt};

    fn decoded(v: &Value) -> Result<String> {
        let bytes = STANDARD.decode(v["gzip"].as_str().unwrap())?;
        let mut out = String::new();
        flate2::read::GzDecoder::new(bytes.as_slice()).read_to_string(&mut out)?;
        Ok(out)
    }
    fn shell(script: &str) -> Command {
        let mut cmd = program("/bin/sh");
        cmd.args(["-c", script]);
        cmd
    }

    #[tokio::test]
    async fn logs_keep_stderr_and_newest_complete_lines_without_running_forever() -> Result<()> {
        let result = capture(shell("echo before; echo after >&2; exit 1"), 5, 200).await?;
        assert!(!result.success && !result.timeout && !result.truncated);
        assert_eq!(result.data, "before\nafter\n");
        let result = capture(shell("printf 'first line\\nlast line\\n'"), 5, 14).await?;
        assert!(result.success && result.truncated);
        assert_eq!(result.data, "last line\n");
        let timed = capture(shell("exec sleep 2"), 0, 256).await?;
        assert!(timed.timeout && !timed.success);
        let rows = "early\n".repeat(501) + "Готово\n";
        let part = bundle(&rows, 500, false)?;
        assert_eq!(part["lines"], 500);
        assert!(part["truncated"] == true);
        let tail = decoded(&part)?;
        assert!(tail.starts_with("[Показан конец") && tail.ends_with("Готово\n"));
        assert_eq!(tail.lines().count(), 501);
        Ok(())
    }

    #[test]
    fn download_bounds_random_output_and_removes_multiline_credentials() -> Result<()> {
        let boundary = "OPENSSH PRIVATE KEY";
        let text = format!(
            "OK\nAuthorization: Bearer private-a\nSet-Cookie: private-b\n-----BEGIN {boundary}-----\nprivate-c\n-----END {boundary}-----\nrepo https://private-d@example.org\napi_key=private-e\nprivate-f\nend"
        );
        let redacted = clean(&text, &["private-f"]);
        assert!(!redacted.contains("private-"));
        assert!(redacted.starts_with("OK\n") && redacted.ends_with("end\n"));
        let mut random = vec![0u8; 1024 * 1024];
        use rand::{RngCore, SeedableRng};
        rand::rngs::StdRng::seed_from_u64(21).fill_bytes(&mut random);
        let packed = bundle(&(STANDARD.encode(random) + "\ntail\n"), 500, false)?;
        assert!(packed["truncated"] == true);
        assert!(decoded(&packed)?.ends_with("tail\n"));
        assert!(serde_json::to_vec(&packed)?.len() < 1024 * 1024);
        Ok(())
    }

    #[tokio::test]
    async fn build_failure_for_nested_overlay_keeps_safe_root_owned_diagnostics() -> Result<()> {
        let root = tempfile::tempdir()?;
        let cfg: crate::deploy::Config = serde_json::from_value(
            json!({"project":"api","instance":"prod","method":"docker","source":"Dockerfile","port":8080,"env":{"EXAMPLE":"fixture-value"}}),
        )?;
        let dir = crate::runtime::state_dir(root.path(), &cfg.id());
        fs::create_dir_all(&dir)?;
        let cmd = shell(
            "echo 'RUN build'; echo fixture-value; echo 'failed to mount overlay upperdir=/var/lib/containerd/1: invalid argument' >&2; exit 1",
        );
        let failure = build(cmd, root.path(), &cfg).await.unwrap_err();
        assert_eq!(failure.to_string(), OVERLAY_ERROR);
        assert_eq!(crate::problem::code(&failure), "build_log");
        assert_eq!(
            fs::metadata(build_file(root.path(), &cfg.id()))?
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let saved = decoded(&export(root.path(), "build:api:prod", 500).await?)?;
        assert!(fs::read_dir(&dir)?.next().is_none());
        assert!(
            saved.contains("RUN build")
                && saved.contains(OVERLAY_ERROR)
                && !saved.contains("fixture-value")
        );
        build(shell("echo clean"), root.path(), &cfg).await?;
        let replaced = decoded(&export(root.path(), "build:api:prod", 2000).await?)?;
        assert!(
            replaced.contains("Сборка завершена")
                && replaced.contains("clean")
                && !replaced.contains(OVERLAY_ERROR)
        );
        for (msg, expected) in [
            ("no space left on device", DISK_ERROR),
            ("pull access denied", FETCH_ERROR),
            ("RUN exited 1", BUILD_ERROR),
            ("overlayfs: not supported as upperdir", OVERLAY_ERROR),
        ] {
            assert_eq!(build_reason(msg), expected);
            assert!(build_message(expected));
        }
        assert!(!build_message("untrusted process output"));
        for target in [
            "build:../escaped:prod",
            "build:missing:dev",
            "build:no-instance",
            "systemd:--unit",
            "docker:--privileged",
            "docker:./etc",
            "systemd:arivo-broker@0.service",
        ] {
            assert!(export(root.path(), target, 500).await.is_err(), "{target}");
        }
        assert!(export(root.path(), "server:journal", 0).await.is_err());
        assert!(export(root.path(), "panel:arivo", 10001).await.is_err());
        assert!(
            log_source("panel:arivo", Some(500))?
                .as_std()
                .get_args()
                .any(|a| a == "arivo.service")
        );
        Ok(())
    }
}
