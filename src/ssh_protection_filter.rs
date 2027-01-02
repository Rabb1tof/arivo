//! Fail2ban expands stored expressions before reporting them through get.
//! Verify both forms against the same stock filter so a port change cannot
//! activate an administrator's pending filter edits.
use super::{FILTER, Result, digest, ensure, output};
use std::{
    io::Write,
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::Stdio,
};
use tokio::process::Command;

const FIELDS: [&str; 11] = [
    "prefregex",
    "failregex",
    "ignoreregex",
    "usedns",
    "maxlines",
    "datepattern",
    "logencoding",
    "logtimezone",
    "ignoreself",
    "ignorecommand",
    "ignorecache",
];

// For each supported stock filter: SHA-256 of the filter records from -d,
// then SHA-256 of the newline-separated hex digests of the get responses in
// FIELDS order. No trailing newline in either input. The mutable policy
// values, source and firewall action are checked separately.
const PAIRS: [(&str, &str); 3] = [
    // Ubuntu 22.04, 0.11.2
    (
        "85dce337155f671268ed22100b89aec739d023b14fd4612649d6d19a7aaf4447",
        "1837092232d87c2d9cba45e9fe5bce6f20be86d8c13efc37bba2ef52983b0b55",
    ),
    // Debian 12 and Ubuntu 24.04, 1.0.2
    (
        "cc6bded6a4f0ddc45fcb24682b7b7997b79b90c4bc000c05c52b66c0c2f768c1",
        "1217ba649c991539e31b0501d186eaa3a4247cd49e1578da5392fa30ffedfa79",
    ),
    // Debian 13 and Ubuntu 26.x, 1.1.0
    (
        "e7792c31615015431eff6e31d38490f480a5cbdb4980b713c23941337806af7c",
        "b23c1ee93d92b7ed5db4ee7f8ccf7461438195aa01f840b075321f30bd752321",
    ),
];

pub(super) struct Filter {
    stamp: String,
    maxmatches: u64,
}

fn responses(raw: &str) -> Result<Filter> {
    let mut parts = raw.split("fail2ban> ");
    let _banner = parts.next();
    let mut hashes = Vec::with_capacity(FIELDS.len());
    for _ in FIELDS {
        // An unanswered command produces an adjacent prompt. Even a valid
        // empty ignorecommand response must end with its own newline.
        let line = parts
            .next()
            .and_then(|v| v.strip_suffix('\n'))
            .ok_or(FILTER)?;
        hashes.push(digest(line));
    }
    let maxmatches = parts
        .next()
        .and_then(|v| v.strip_suffix('\n'))
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or(FILTER)?;
    ensure!(parts.next() == Some("") && parts.next().is_none(), FILTER);
    Ok(Filter {
        stamp: digest(hashes.join("\n")),
        maxmatches,
    })
}

// A fixed batch of read-only commands for one official client process.
// The pipe avoids terminal prompts for input, a shell and a history file.
fn input() -> Result<OwnedFd> {
    let (reader, mut writer) = UnixStream::pair().map_err(|_| FILTER)?;
    for key in FIELDS.into_iter().chain(["maxmatches"]) {
        writeln!(writer, "get sshd {key}").map_err(|_| FILTER)?;
    }
    writeln!(writer, "exit").map_err(|_| FILTER)?;
    Ok(OwnedFd::from(reader))
}

pub(super) async fn read(cmd: &mut Command) -> Result<Filter> {
    cmd.env("INPUTRC", "/dev/null")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONNOUSERSITE", "1")
        .stdin(Stdio::from(input()?));
    // broker::program uses a nonexistent home and kills the child on drop,
    // including timeout, output overflow and cancellation by the caller.
    let bytes = output(cmd, 5, 256 * 1024).await.map_err(|_| FILTER)?;
    responses(std::str::from_utf8(&bytes).map_err(|_| FILTER)?)
}

fn stored(dump: &str) -> Result<Filter> {
    let mut rows = Vec::new();
    let mut matches = None;
    for line in dump.lines() {
        let Some(record) = line
            .strip_prefix("['set', 'sshd', '")
            .or_else(|| line.strip_prefix("['multi-set', 'sshd', '"))
        else {
            continue;
        };
        let (key, _) = record.split_once('\'').ok_or(FILTER)?;
        match key {
            // These have their own strict checks in source_matches/compiled.
            "addaction" | "action" | "maxretry" | "findtime" | "bantime" | "addignoreip"
            | "addjournalmatch" | "addlogpath" => continue,
            "maxmatches" => {
                let value = line
                    .strip_prefix("['set', 'sshd', 'maxmatches', ")
                    .and_then(|value| value.strip_suffix(']'))
                    .and_then(|value| value.parse::<u64>().ok())
                    .ok_or(FILTER)?;
                ensure!(matches.replace(value).is_none(), FILTER);
            }
            _ => {
                ensure!(rows.len() < 7, FILTER);
                rows.push(line);
            }
        }
    }
    ensure!(rows.len() == 7, FILTER);
    Ok(Filter {
        stamp: digest(rows.join("\n")),
        maxmatches: matches.ok_or(FILTER)?,
    })
}

fn same(disk: &Filter, live: &Filter) -> bool {
    disk.maxmatches == live.maxmatches
        && PAIRS.contains(&(disk.stamp.as_str(), live.stamp.as_str()))
}

pub(super) fn validate(dump: &str, live: &Filter) -> Result<()> {
    ensure!(same(&stored(dump)?, live), FILTER);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::program;

    #[test]
    fn client_receives_only_fixed_reads_and_exit() -> Result<()> {
        use std::io::Read;
        let mut batch = String::new();
        UnixStream::from(input()?).read_to_string(&mut batch)?;
        assert_eq!(batch.lines().count(), 13);
        for (command, key) in batch.lines().zip(FIELDS.into_iter().chain(["maxmatches"])) {
            assert_eq!(command, format!("get sshd {key}"));
        }
        assert!(batch.ends_with("\nexit\n"));
        Ok(())
    }

    #[test]
    fn only_a_matching_pair_and_maxmatches_can_authorize_reload() -> Result<()> {
        let profile = |stamp: &str, maxmatches| Filter {
            stamp: stamp.into(),
            maxmatches,
        };
        for (disk, running) in PAIRS {
            let disk = profile(disk, 12);
            assert!(same(&disk, &profile(running, 12)));
            assert!(!same(&disk, &profile(running, 8)));
            for (_, other) in PAIRS {
                assert_eq!(same(&disk, &profile(other, 12)), other == running);
            }
        }
        let stub = [
            "usedns",
            "prefregex",
            "maxlines",
            "addfailregex",
            "datepattern",
            "ignorecommand",
            "logencoding",
        ]
        .map(|field| format!("['set', 'sshd', '{field}', 'fixture']"))
        .join("\n");
        let dump = format!("{stub}\n['set', 'sshd', 'maxmatches', 5]");
        let disk = stored(&dump)?;
        assert_eq!(disk.maxmatches, 5);
        assert_eq!(disk.stamp, digest(&stub));
        let policy = format!(
            "{dump}\n['set', 'sshd', 'maxretry', 5]\n['set', 'sshd', 'addignoreip', '192.0.2.1']"
        );
        assert_eq!(stored(&policy)?.stamp, disk.stamp);
        assert!(
            stored(&format!(
                "{dump}\n['set', 'sshd', 'addignoreregex', 'custom']"
            ))
            .is_err()
        );
        assert!(stored(&stub).is_err());
        assert!(stored(&format!("{dump}\n{dump}")).is_err());
        let changed = dump.replace("addfailregex', 'fixture", "addfailregex', 'aggressive");
        assert_ne!(stored(&changed)?.stamp, disk.stamp);
        let error = validate(&changed, &profile(PAIRS[0].1, 5)).unwrap_err();
        assert_eq!(crate::problem::detail(&error).key, FILTER.0);
        assert!(!error.to_string().contains("aggressive"));
        Ok(())
    }

    #[tokio::test]
    async fn bounded_batch_requires_complete_responses_and_cannot_leak_command_output() -> Result<()>
    {
        let mut output = String::from("fixture\n");
        for field in FIELDS {
            output.push_str("fail2ban> ");
            if field != "ignorecommand" {
                output.push_str(field);
            }
            output.push('\n');
        }
        output.push_str("fail2ban> 5\nfail2ban> ");
        let response = read(program("/usr/bin/printf").args(["%s", &output])).await?;
        assert_eq!(response.maxmatches, 5);
        assert!(responses(&output.replace("fail2ban> \n", "fail2ban> ")).is_err());
        assert!(responses(&output.replace("fail2ban> 5", "fail2ban> unavailable")).is_err());
        assert!(responses(&format!("{output}extra\nfail2ban> ")).is_err());
        assert!(
            read(program("/usr/bin/printf").args(["%s", "private"]))
                .await
                .is_err()
        );
        assert!(
            read(program("/usr/bin/printf").arg("%300000s"))
                .await
                .is_err()
        );
        Ok(())
    }
}
