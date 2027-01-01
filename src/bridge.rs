//! A socket-activated, unprivileged companion to Traefik. It never proxies
//! requests or reads panel state. Only the cookie filter sees request cookies.
use crate::util::{hostname, secure_eq};
use anyhow::{Result, ensure};
use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::{
    fs,
    io::Read,
    net::{Ipv4Addr, SocketAddr},
    os::{fd::FromRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
};

pub const PORT: u16 = 28731;
pub const CHALLENGE: &str = "/.well-known/acme-challenge/";

pub async fn serve() -> Result<()> {
    ensure!(
        !crate::install::root()
            && std::env::var("LISTEN_PID")? == std::process::id().to_string()
            && std::env::var("LISTEN_FDS")? == "1",
        crate::language::Msg("server.automation.bridge")
    );
    // SAFETY: duplicate the inherited socket and own only that copy. Even a
    // manually invoked command with forged LISTEN_* cannot steal another fd.
    let fd = unsafe { libc::dup(3) };
    ensure!(fd >= 0, crate::language::Msg("server.automation.socket"));
    let listener = unsafe { std::net::TcpListener::from_raw_fd(fd) };
    ensure!(
        listener.local_addr()? == SocketAddr::from((Ipv4Addr::LOCALHOST, PORT)),
        crate::language::Msg("server.automation.bridge_address")
    );
    listener.set_nonblocking(true)?;
    let dir = std::env::var_os("CREDENTIALS_DIRECTORY")
        .ok_or(crate::language::Msg("server.automation.key"))?;
    let token = fs::read_to_string(PathBuf::from(dir).join("bridge"))?;
    ensure!(
        token.len() == 43,
        crate::language::Msg("server.automation.damaged_key")
    );
    axum::serve(tokio::net::TcpListener::from_std(listener)?, router(token)).await?;
    Ok(())
}

pub(crate) fn router(token: String) -> Router {
    Router::new().fallback(handle).with_state(token)
}

async fn handle(State(token): State<String>, request: Request) -> Response {
    let headers = request.headers();
    let uri = request.uri();
    let method = request.method();
    // Traefik overwrites both private headers on the bridge service only.
    // Neither the destination nor the URI is taken from X-Forwarded-*.
    let field = |key| headers.get(key).and_then(|h| h.to_str().ok()).unwrap_or("");
    if !secure_eq(field("x-arivo-bridge"), &token) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let action = field("x-arivo-action");
    if method == Method::GET && uri.path() == "/cookies" && action.is_empty() {
        return filtered(headers);
    }
    let navigation = matches!(*method, Method::GET | Method::HEAD);
    if matches!(action, "challenge" | "transferred")
        && navigation
        && let Some(name) = uri.path().strip_prefix(CHALLENGE)
    {
        let root = if action == "challenge" {
            "/run/arivo-challenges"
        } else {
            crate::gateway_tls::TRANSFER_WEBROOT
        };
        if let Some(answer) = challenge(Path::new(root), name) {
            return answer.into_response();
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some((kind @ ("navigation" | "redirect"), host)) = action.split_once(':')
        && hostname(host).is_ok()
        && let Some(path) = uri.path_and_query()
        && path.as_str().starts_with('/')
    {
        if kind == "navigation" && !navigation {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, "GET, HEAD")],
            )
                .into_response();
        }
        return (
            StatusCode::TEMPORARY_REDIRECT,
            [(header::LOCATION, format!("https://{host}{path}"))],
        )
            .into_response();
    }
    StatusCode::NOT_FOUND.into_response()
}

// ForwardAuth removes the original Cookie *even if* the response contains no
// Cookie. Preserve application values, including '=' and non-UTF8 header bytes.
fn filtered(headers: &HeaderMap) -> Response {
    let mut cookies = Vec::new();
    for pair in headers
        .get_all(header::COOKIE)
        .iter()
        .flat_map(|h| h.as_bytes().split(|&b| b == b';'))
        .map(<[u8]>::trim_ascii)
    {
        let name = pair
            .split(|&b| b == b'=')
            .next()
            .unwrap_or_default()
            .trim_ascii();
        if pair.is_empty()
            || name.strip_prefix(b"arivo_").is_some_and(|suffix| {
                !suffix.is_empty() && suffix.iter().all(u8::is_ascii_hexdigit)
            })
        {
            continue;
        }
        if !cookies.is_empty() {
            cookies.extend_from_slice(b"; ");
        }
        cookies.extend_from_slice(pair);
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    if !cookies.is_empty() {
        let Ok(value) = HeaderValue::from_bytes(&cookies) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        response.headers_mut().insert(header::COOKIE, value);
    }
    response
}

fn challenge(dir: &Path, name: &str) -> Option<String> {
    if !(1..=255).contains(&name.len())
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(name))
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut answer = String::new();
    file.take(1025).read_to_string(&mut answer).ok()?;
    (answer.len() <= 1024 && answer.strip_prefix(name)?.starts_with('.')).then_some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ip_challenge_is_one_regular_bounded_token_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let name = "9aB-xYZ_2";
        fs::write(dir.path().join(name), "9aB-xYZ_2.expected")?;
        assert_eq!(
            challenge(dir.path(), name).as_deref(),
            Some("9aB-xYZ_2.expected")
        );
        std::os::unix::fs::symlink(dir.path().join(name), dir.path().join("link"))?;
        fs::write(dir.path().join("other"), "not-this-token.answer")?;
        fs::write(
            dir.path().join("huge"),
            format!("huge.{}", "x".repeat(1024)),
        )?;
        for bad in [
            "",
            "/",
            "../private",
            "file.pem",
            "%2e",
            "link",
            "other",
            "huge",
        ] {
            assert!(challenge(dir.path(), bad).is_none());
        }
        Ok(())
    }
}
