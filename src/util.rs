use anyhow::{Result, ensure};
use argon2::password_hash::rand_core::{OsRng, RngCore};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// A pipe reader such as a status filter can exit before the command finishes.
/// The operation has already completed. Do not panic or repeat it.
pub fn print_line(value: impl std::fmt::Display) -> std::io::Result<()> {
    use std::io::{self, Write};
    match writeln!(io::stdout().lock(), "{value}") {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

pub fn random_token(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
pub fn digest(bytes: impl AsRef<[u8]>) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
}
pub fn secure_eq(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

pub fn write_atomic(path: &Path, content: impl AsRef<[u8]>, mode: u32) -> Result<()> {
    let dir = path
        .parent()
        .ok_or(crate::language::Msg("server.field.directory"))?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(content.as_ref())?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}
pub fn text<'v>(v: &'v Value, key: &str) -> Result<&'v str> {
    v.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            crate::language::Text {
                key: "server.field.required",
                args: serde_json::json!({"key":key}),
            }
            .into()
        })
}
pub fn ident(name: &str) -> Result<&str> {
    checked_name(name, 64)
}

// A Compose container includes a project prefix and a replica number in
// addition to the service name. Keep the 64-byte limit for Arivo inputs.
pub(crate) fn docker_name(name: &str) -> Result<&str> {
    checked_name(name, 128)
}

fn checked_name(name: &str, max: usize) -> Result<&str> {
    ensure!(
        (1..=max).contains(&name.len())
            && name.as_bytes()[0].is_ascii_alphanumeric()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
            && !name.contains(".."),
        crate::language::Msg("server.team.invalid_name")
    );
    Ok(name)
}
pub fn hostname(name: &str) -> Result<&str> {
    ensure!(
        name.len() <= 253
            && name.contains('.')
            && !name.ends_with('.')
            && matches!(url::Host::parse(name), Ok(url::Host::Domain(host)) if host == name)
            && name.split('.').all(|label| !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')),
        crate::language::Msg("server.team.domain")
    );
    Ok(name)
}
pub fn safe_file(path: &str) -> Result<&str> {
    ensure!(
        !path.is_empty()
            && path.len() <= 512
            && !path.starts_with(['/', '-'])
            && path.split('/').all(|p| !matches!(p, "" | "." | ".."))
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./-+".contains(&b)),
        crate::language::Msg("server.team.relative")
    );
    Ok(path)
}
pub fn field<'v>(v: &'v Value, k: &str) -> &'v str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

pub(crate) fn size_text(n: u64) -> crate::language::Text {
    let mut value = n as f64;
    let mut key = "server.report.bytes";
    for next in [
        "server.report.kib",
        "server.report.mib",
        "server.report.gib",
        "server.report.tib",
        "server.report.pib",
        "server.report.eib",
    ] {
        if value < 1024. {
            break;
        }
        key = next;
        value /= 1024.;
    }
    crate::language::Text {
        key,
        args: serde_json::json!({"value":(value*100.).round()/100.}),
    }
}

// Keep the UTC instant and second precision fixed. Only the order and
// separators of the date components depend on the reading language.
pub(crate) fn utc_stamp(at: i64) -> crate::language::Text {
    use crate::language::{Msg, Text};
    use serde_json::json;
    let Ok(t) = time::OffsetDateTime::from_unix_timestamp(at) else {
        return Msg("server.report.time_unknown").into();
    };
    Text {
        key: "server.ssh_watch.time",
        args: json!({"year":format!("{:04}",t.year()),"month":format!("{:02}",u8::from(t.month())),
            "day":format!("{:02}",t.day()),"clock":format!("{:02}:{:02}:{:02}",t.hour(),t.minute(),t.second())}),
    }
}

pub fn moscow_time(ts: i64) -> Option<time::OffsetDateTime> {
    time::OffsetDateTime::from_unix_timestamp(ts)
        .ok()?
        .checked_to_offset(time::UtcOffset::from_hms(3, 0, 0).ok()?)
}
