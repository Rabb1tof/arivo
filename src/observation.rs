//! Fixed-destination health checks. The hub chooses only from a deployment's
//! recorded public bindings. Resolve once per check and pin the selected IP.
use crate::{
    deploy::{Config, Protocol},
    language::{Msg, Text},
    now, runtime,
    util::hostname,
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::TcpStream, time::timeout};

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub instance: String,
    pub host: String,
    pub port: u16,
    pub kind: String,
    pub expected: Option<IpAddr>,
    pub code: u16,
}
pub fn public(address: IpAddr) -> bool {
    let ip = address.to_canonical();
    crate::install::candidate(ip)
        && match ip {
            IpAddr::V4(v) => !matches!(
                v.octets(),
                [192, 0, 0, _] | [192, 88, 99, _] | [168, 63, 129, 16]
            ),
            IpAddr::V6(v) => !matches!(
                v.segments(),
                [0x2001, 0..=0x1ff, ..] | [0x2002, ..] | [0x3fff, ..]
            ),
        }
}
pub fn choices(c: &Config, address: Option<IpAddr>) -> Vec<Site> {
    let mut list = Vec::new();
    let mut add = |host: String, port, kind: &str, expected| {
        list.push(Site {
            instance: c.id(),
            host,
            port,
            kind: kind.into(),
            expected,
            code: 0,
        })
    };
    for host in &c.domains {
        if hostname(host).is_err() || host.ends_with(".test") || host.ends_with(".local") {
            continue;
        }
        for kind in ["https", "tls", "dns", "tcp"] {
            add(host.clone(), 443, kind, None);
        }
    }
    if let Some(ip) = address.filter(|v| public(*v)) {
        if c.publish > 0 {
            for kind in ["http", "tcp"] {
                add(ip.to_string(), c.publish, kind, None);
            }
        }
        for binding in c
            .ports
            .iter()
            .filter(|b| b.public && b.protocol == Protocol::Tcp)
        {
            add(ip.to_string(), binding.host, "tcp", None)
        }
    }
    list
}
pub fn sites(root: &Path) -> Result<Value> {
    published(root, crate::install::local_ip())
}

// active.json is replaced atomically by the executor. Read each published
// manifest once; walking deployment_index would contend with lengthy
// backups and would re-read the same private configuration a second time.
fn published(root: &Path, address: Option<IpAddr>) -> Result<Value> {
    let base = root.join("instances");
    let mut sites = Vec::new();
    if !base.try_exists()? {
        return Ok(json!(sites));
    }
    for entry in std::fs::read_dir(base)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let active = entry.path().join("active.json");
        if !active.try_exists()? {
            continue;
        }
        let item: crate::deploy::Deployment =
            serde_json::from_slice(&runtime::read_limited(&active, 1024 * 1024)?)?;
        ensure!(
            entry.file_name() == runtime::workload_id(&item.config.id()).as_str(),
            crate::language::Msg("server.ops.address_record")
        );
        sites.extend(choices(&item.config, address));
    }
    Ok(json!(sites))
}
impl Site {
    pub fn matches(&self, available: &[Self]) -> bool {
        available.iter().any(|a| {
            a.instance == self.instance
                && a.host == self.host
                && a.port == self.port
                && a.kind == self.kind
        })
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.instance
                .split_once(':')
                .is_some_and(|(p, i)| crate::deploy::slug(p) && crate::deploy::slug(i)),
            crate::language::Msg("server.gateway.choose_instance")
        );
        ensure!(
            self.port > 0 && self.expected.is_none_or(public),
            crate::language::Msg("server.ops.external_address")
        );
        ensure!(
            self.code == 0
                || (matches!(self.kind.as_str(), "http" | "https")
                    && (100..600).contains(&self.code)),
            crate::language::Msg("server.ops.http_code")
        );
        if let Ok(ip) = self.host.parse::<IpAddr>() {
            ensure!(
                public(ip)
                    && matches!(self.kind.as_str(), "http" | "tcp")
                    && self.expected.is_none(),
                crate::language::Msg("server.ops.published_port")
            );
        } else {
            hostname(&self.host)?;
            ensure!(
                self.port == 443
                    && matches!(self.kind.as_str(), "https" | "tls" | "dns" | "tcp")
                    && !self.host.ends_with(".test")
                    && !self.host.ends_with(".local"),
                crate::language::Msg("server.ops.public_domain")
            );
        }
        Ok(())
    }
}
#[derive(Debug)]
struct RestrictedAddress;
impl std::fmt::Display for RestrictedAddress {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        crate::language::Msg("server.ops.private_address").fmt(out)
    }
}
impl std::error::Error for RestrictedAddress {}

pub(crate) fn dns_error(error: &anyhow::Error) -> crate::language::Text {
    use crate::language::Msg;
    if error.is::<RestrictedAddress>() {
        Msg("server.ops.private_address").into()
    } else {
        crate::problem::presentation(error)
            .unwrap_or_else(|| Msg("server.diagnosis.dns_failed").into())
    }
}

pub async fn addresses(host: &str, port: u16) -> Result<Vec<IpAddr>> {
    ensure!(
        !host.ends_with(".invalid"),
        crate::language::Msg("server.ops.invalid_tld")
    );
    let values = timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host((host, port)),
    )
    .await
    .map_err(|e| crate::language::Msg("server.ops.dns_time").because(e))?
    .map_err(|e| crate::language::Msg("server.ops.dns_address").because(e))?;
    let addresses = values
        .map(|s| s.ip().to_canonical())
        .take(33)
        .collect::<Vec<_>>();
    ensure!(
        !addresses.is_empty() && addresses.len() <= 32,
        crate::language::Msg("server.ops.resolve")
    );
    ensure!(addresses.iter().all(|ip| public(*ip)), RestrictedAddress);
    Ok(addresses)
}
pub async fn tls(host: &str, addr: SocketAddr) -> Result<()> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // A standalone HTTP-only panel may not yet have a process TLS provider.
    // In that case use its verified HTTPS client on the same pinned address.
    let Some(provider) = rustls::crypto::CryptoProvider::get_default().cloned() else {
        let client = reqwest::Client::builder()
            .no_proxy()
            .https_only(true)
            .timeout(Duration::from_secs(8))
            .redirect(reqwest::redirect::Policy::none())
            .resolve(host, addr)
            .build()?;
        client
            .head(format!("https://{host}:{}/", addr.port()))
            .send()
            .await
            .map_err(|e| Msg("server.ops.tls_check").because(e))?;
        return Ok(());
    };
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(cfg));
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|e| Msg("server.ops.tls_name").because(e))?;
    let socket = TcpStream::connect(addr)
        .await
        .map_err(|e| Msg("server.ops.tcp").because(e))?;
    connector
        .connect(name, socket)
        .await
        .map_err(|e| Msg("server.ops.certificate").because(e))?;
    Ok(())
}
async fn wire(site: &Site, ip: IpAddr) -> Result<(bool, u16, Text)> {
    let addr = SocketAddr::new(ip, site.port);
    match site.kind.as_str() {
        "dns" => Ok((true, 0, Text::literal(format!("DNS · {ip}")))),
        "tcp" => {
            TcpStream::connect(addr)
                .await
                .map_err(|e| Msg("server.ops.no_tcp").because(e))?;
            Ok((true, 0, Msg("server.ops.port_open").into()))
        }
        "tls" => {
            tls(&site.host, addr).await?;
            Ok((true, 0, Msg("server.ops.tls_verified").into()))
        }
        "http" | "https" => {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(8))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .resolve(&site.host, addr)
                .build()?;
            let host = if site.host.contains(':') {
                format!("[{}]", site.host)
            } else {
                site.host.clone()
            };
            let res = client
                .get(format!("{}://{host}:{}/", site.kind, site.port))
                .header("x-arivo-probe", "1")
                .send()
                .await
                .map_err(|e| Msg("server.ops.http").because(e))?;
            let code = res.status().as_u16();
            let ok = if site.code > 0 {
                code == site.code
            } else {
                (200..400).contains(&code)
            };
            Ok((ok, code, Text::literal(format!("HTTP {code}"))))
        }
        _ => bail!(crate::language::Msg("server.ops.probe_kind")),
    }
}
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Sample {
    pub at: i64,
    pub ok: Option<bool>,
    pub elapsed_ms: u64,
    pub status: u16,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) detail_key: Option<String>,
}

impl Sample {
    // Older readers keep seeing plain text. A sample can carry only a
    // fixed, argument-free probe caption or its existing protocol detail.
    fn known(key: &str) -> Option<Msg> {
        if !matches!(
            key,
            "server.ops.invalid_tld"
                | "server.ops.dns_time"
                | "server.ops.dns_address"
                | "server.ops.resolve"
                | "server.ops.no_probe"
                | "server.ops.tls_check"
                | "server.ops.tls_name"
                | "server.ops.tcp"
                | "server.ops.certificate"
                | "server.ops.no_tcp"
                | "server.ops.http"
                | "server.ops.probe_kind"
                | "server.ops.expected_ip"
                | "server.ops.probe_timeout"
                | "server.ops.port_open"
                | "server.ops.tls_verified"
                | "server.automation.executor"
                | "server.automation.addresses"
                | "server.automation.unconfirmed"
                | "server.automation.revoked"
                | "server.automation.disabled"
                | "server.automation.node"
                | "server.automation.stale"
                | "server.automation.observer_offline"
                | "server.automation.observer_reply"
                | "server.automation.overloaded"
                | "server.availability.interrupted"
                | "server.availability.paused"
                | "server.availability.resumed"
                | "server.availability.unavailable"
                | "server.availability.failed"
        ) {
            return None;
        }
        Msg::known(key)
    }

    pub(crate) fn cause(error: &anyhow::Error, fallback: Msg) -> Msg {
        crate::problem::presentation(error)
            .and_then(|label| Self::known(label.key))
            .unwrap_or(fallback)
    }

    fn failure(error: anyhow::Error, elapsed_ms: u64) -> Self {
        if error.is::<RestrictedAddress>() {
            return Self::unknown(Msg("server.ops.no_probe"));
        }
        let message = Self::cause(&error, Msg("server.availability.failed"));
        Self {
            ok: Some(false),
            elapsed_ms,
            ..Self::unknown(message)
        }
    }

    pub(crate) fn unknown(message: Msg) -> Self {
        Self {
            at: now(),
            detail: message.english(),
            detail_key: Some(message.0.into()),
            ..Default::default()
        }
    }

    pub(crate) fn receive(&mut self) {
        if self.detail.chars().count() > 180 {
            self.detail = self.detail.chars().take(180).collect();
            self.detail_key = None;
        }
        if self
            .detail_key
            .as_deref()
            .is_some_and(|key| key != "server.value.literal" && Self::known(key).is_none())
        {
            self.detail_key = None;
        }
    }

    fn caption(&self) -> Text {
        match self.detail_key.as_deref() {
            Some("server.value.literal") => Text::literal(&self.detail),
            key => key
                .and_then(Self::known)
                .map(Msg::presentation)
                .unwrap_or_else(|| Text::original(&self.detail)),
        }
    }

    pub(crate) fn alert_detail(&self) -> Text {
        // Do not forward arbitrary legacy observer prose to a destination.
        let label = self.caption();
        if matches!(label.key, "server.detail.original" | "server.value.literal") {
            if self.status > 0 {
                return Text::literal(format!("HTTP {}", self.status));
            }
            return Msg("server.availability.legacy").into();
        }
        label
    }

    pub(crate) fn public(&self) -> Value {
        let detail = self.caption();
        json!({"at":self.at,"ok":self.ok,"elapsed_ms":self.elapsed_ms,"status":self.status,
            "detail":detail.to_string(),"labels":{"detail":detail}})
    }
}
pub async fn measure(site: &Site) -> Result<Sample> {
    site.validate()?;
    let start = Instant::now();
    let result = timeout(Duration::from_secs(12), async {
        let ips = addresses(&site.host, site.port).await?;
        if let Some(expected) = site.expected {
            ensure!(
                ips.contains(&expected),
                crate::language::Msg("server.ops.expected_ip")
            );
        }
        let ip = site.expected.unwrap_or(ips[0]);
        wire(site, ip).await
    })
    .await;
    let (ok, status, detail) = match result {
        Ok(Ok(value)) => value,
        Ok(Err(e)) => return Ok(Sample::failure(e, start.elapsed().as_millis() as u64)),
        Err(_) => (false, 0, Msg("server.ops.probe_timeout").into()),
    };
    Ok(Sample {
        at: now(),
        ok: Some(ok),
        elapsed_ms: start.elapsed().as_millis() as u64,
        status,
        detail: detail.english(),
        detail_key: Some(detail.key.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_refused_address_is_not_a_failed_probe_in_any_language() {
        for (tag, expected) in [
            ("ru", "Запрос не выполнялся"),
            ("de", "Keine Anfrage gesendet"),
            ("en", "No request was sent"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let refusal = addresses("127.0.0.1", 443).await.unwrap_err();
                    let same_words = anyhow::Error::msg(refusal.to_string());
                    assert_eq!(dns_error(&refusal).key, "server.ops.private_address");
                    assert_eq!(dns_error(&same_words).key, "server.diagnosis.dns_failed");
                    let resolver =
                        Msg("server.ops.dns_address").because(anyhow::anyhow!("private"));
                    let detail = dns_error(&resolver);
                    assert_eq!(detail.key, "server.ops.dns_address");
                    assert_eq!(detail.args, json!({}));
                    let unknown = Sample::failure(refusal, 5);
                    assert_eq!(unknown.ok, None);
                    assert!(
                        unknown.caption().to_string().contains(expected),
                        "{}",
                        unknown.detail
                    );
                    let failed = Sample::failure(same_words, 7);
                    assert_eq!(failed.ok, Some(false));
                    assert_eq!(failed.elapsed_ms, 7);
                })
                .await;
        }
    }
    #[test]
    fn untrusted_or_truncated_observer_details_never_choose_a_caption_or_leak_into_alerts() {
        let mut sample = Sample {
            detail: "legacy text with private-value".into(),
            detail_key: Some("server.trace.login".into()),
            ok: Some(false),
            ..Default::default()
        };
        sample.receive();
        assert_eq!(sample.detail_key, None);
        assert!(
            sample.public()["detail"]
                .as_str()
                .unwrap()
                .contains("legacy text")
        );
        assert!(!sample.alert_detail().to_string().contains("private-value"));
        sample.detail = "🧪".repeat(181);
        sample.detail_key = Some("server.ops.port_open".into());
        sample.receive();
        assert_eq!(sample.detail.chars().count(), 180);
        assert_eq!(sample.detail_key, None);
        sample.status = 503;
        assert_eq!(sample.alert_detail().to_string(), "HTTP 503");
        assert_eq!(sample.ok, Some(false));
    }

    #[test]
    fn published_bindings_are_current_even_while_an_unrelated_job_holds_the_lock() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let _busy = runtime::lock_raw(root)?;
        let dir = runtime::state_dir(root, "demo:prod");
        std::fs::create_dir_all(&dir)?;
        let mut item = json!({"config":{"project":"demo","instance":"prod","method":"docker","source":"app:1","port":8080,"domains":["site.example.org"]},
            "runtime":{"release":"a".repeat(32),"revision":"","changed":1,"running":true,"targets":["docker:demo"]}});
        let file = dir.join("active.json");
        crate::util::write_atomic(&file, serde_json::to_vec(&item)?, 0o600)?;
        let first: Vec<Site> = serde_json::from_value(published(root, None)?)?;
        assert!(first.iter().any(|v| v.kind == "https"));
        item["config"]["domains"] = json!([]);
        crate::util::write_atomic(&file, serde_json::to_vec(&item)?, 0o600)?;
        assert_eq!(published(root, None)?, json!([]));
        Ok(())
    }

    #[test]
    fn only_a_recorded_public_binding_is_a_probe_target() -> Result<()> {
        for host in [
            "0.0.0.0",
            "127.0.0.1",
            "169.254.169.254",
            "10.0.0.22",
            "172.20.1.1",
            "192.0.2.1",
            "192.168.10.1",
            "::1",
            "fc00::1",
            "::ffff:127.0.0.1",
            "2001:db8::1",
        ] {
            assert!(!public(host.parse()?));
        }
        let cfg: Config = serde_json::from_value(
            json!({"project":"app","instance":"prod","method":"compose","source":"app.yaml","service":"web","domains":["app.example.org","dev.test"],"ports":[{"host":7856,"target":1234,"protocol":"tcp","public":true},{"host":9999,"target":1000,"protocol":"udp","public":true}]}),
        )?;
        let values = choices(&cfg, Some("8.8.8.8".parse()?));
        assert_eq!(values.len(), 5);
        let mut site = values[0].clone();
        assert!(site.matches(&values));
        site.host = "unexpected.example.com".into();
        assert!(!site.matches(&values));
        site.port = 8000;
        assert!(site.validate().is_err());
        assert!(!values.iter().any(|v| v.port == 9999));
        Ok(())
    }
    #[tokio::test]
    async fn single_origin_http_tcp_and_tls_failure_are_observed_without_redirects() -> Result<()> {
        use tokio::io::AsyncWriteExt;
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let endpoint = server.local_addr()?;
        let task = tokio::spawn(async move {
            let (mut socket, _) = server.accept().await.unwrap();
            use tokio::io::AsyncReadExt;
            let mut buf = [0; 1536];
            let _ = socket.read(&mut buf).await;
            socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://untrusted.invalid/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            let _ = server.accept().await;
            let _ = server.accept().await;
        });
        let mut site = Site {
            instance: "web:prod".into(),
            kind: "http".into(),
            host: "127.0.0.1".into(),
            port: endpoint.port(),
            expected: None,
            code: 200,
        };
        assert!(measure(&site).await.is_err());
        let (ok, status, _) = wire(&site, endpoint.ip()).await?;
        assert!(!ok && status == 302);
        site.kind = "tcp".into();
        assert!(wire(&site, endpoint.ip()).await?.0);
        assert!(tls("tls.example.org", endpoint).await.is_err());
        task.await?;
        assert!(addresses("127.0.0.1", 443).await.is_err());
        Ok(())
    }
}
