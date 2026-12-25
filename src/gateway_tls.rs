//! Caddy and Traefik keep their own native ACME accounts. During migration
//! a verified, still-valid public leaf can be served statically until renewal.
//! Local names share a trust anchor across switches; the issuer key never
//! leaves root's state directory or Caddy's original protected PKI.
use crate::{
    broker::{output, program},
    gateway::Engine,
    routes::{self, Route},
    traefik::Certificates,
    util::{digest, write_atomic},
};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{Datelike, Utc};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose, date_time_ymd,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use x509_parser::extensions::GeneralName;

const CADDY_STORAGE: &str = "/var/lib/arivo-caddy/.local/share/caddy";
const CADDY_CA: &str = "/var/lib/arivo-caddy/.local/share/caddy/pki/authorities/local";
pub const TIMER: &str = "/etc/systemd/system/arivo-gateway-renew.timer";
pub const SERVICE: &str = "/etc/systemd/system/arivo-gateway-renew.service";
pub const RENEW_BIN: &str = "/usr/local/lib/arivo/renew";
const DAY: i64 = 86400;

struct Pair {
    chain: Vec<u8>,
    key: Vec<u8>,
    expires: i64,
    renew: i64,
}
impl Pair {
    fn parse(name: &str, chain: Vec<u8>, key: Vec<u8>) -> Result<Self> {
        let leaf =
            CertificateDer::from_pem_slice(&chain).context("Не удалось прочитать сертификат")?;
        let (_, cert) = x509_parser::parse_x509_certificate(&leaf)
            .map_err(|_| anyhow::anyhow!("Проверьте сертификат {name}"))?;
        let valid = cert.validity();
        let issued = valid.not_before.timestamp();
        let expires = valid.not_after.timestamp();
        ensure!(
            issued <= crate::now() && expires > crate::now(),
            "Сертификат {name} недействителен"
        );
        let matches = cert.subject_alternative_name()?.is_some_and(|ext| {
            ext.value.general_names.iter().any(
                |entry| matches!(entry,GeneralName::DNSName(n) if n.eq_ignore_ascii_case(name)),
            )
        });
        ensure!(matches, "Имя {name} отсутствует в сертификате");
        let renew = expires - ((expires - issued) / 4).min(21 * DAY);
        let private =
            PrivateKeyDer::from_pem_slice(&key).context("Не удалось прочитать ключ сертификата")?;
        let signer = rustls::crypto::ring::sign::any_supported_type(&private)
            .context("Неподдерживаемый ключ сертификата")?;
        rustls::sign::CertifiedKey::new(vec![leaf.clone()], signer)
            .keys_match()
            .context("Ключ не соответствует сертификату")?;
        Ok(Self {
            chain,
            key,
            expires,
            renew,
        })
    }
    fn save(&self, dir: &Path) -> Result<(PathBuf, PathBuf)> {
        // Parent executor directory is root-only. The namespace of a single
        // DynamicUser can bind-mount this subdirectory read-only.
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
        let name = digest(&self.chain);
        let crt = dir.join(format!("{name}.crt"));
        let key = dir.join(format!("{name}.key"));
        if fs::read(&crt).ok().as_deref() != Some(&self.chain)
            || fs::read(&key).ok().as_deref() != Some(&self.key)
        {
            write_atomic(&key, &self.key, 0o444)?;
            write_atomic(&crt, &self.chain, 0o444)?;
        }
        Ok((crt, key))
    }
}

fn issuer_dir(root: &Path) -> PathBuf {
    let own = root.join("gateway-ca");
    if own.exists() || !Path::new(CADDY_CA).join("root.crt").is_file() {
        own
    } else {
        CADDY_CA.into()
    }
}

pub(crate) fn authority(root: &Path) -> Result<String> {
    let file = issuer_dir(root).join("root.crt");
    let bytes = crate::runtime::read_limited(&file, 64 * 1024)
        .context("Центр .test ещё не создан. Откройте локальный сайт и повторите проверку")?;
    let pem = String::from_utf8(bytes)?;
    ensure!(
        !pem.contains("PRIVATE KEY") && pem.contains("BEGIN CERTIFICATE"),
        "Проверьте сертификат .test"
    );
    Ok(pem)
}

fn date(d: chrono::DateTime<Utc>) -> time::OffsetDateTime {
    date_time_ymd(d.year(), d.month() as u8, d.day() as u8)
}
fn local(root: &Path, name: &str) -> Result<Pair> {
    crate::util::hostname(name)?;
    ensure!(
        name.ends_with(".test"),
        "Локальный центр выпускает только сертификаты .test"
    );
    let index = root.join("gateway-local").join(name);
    let served = root.join("served");
    if let Ok(hash) = fs::read_to_string(&index)
        && hash.len() == 64
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
        && let (Ok(crt), Ok(key)) = (
            fs::read(served.join(format!("{hash}.crt"))),
            fs::read(served.join(format!("{hash}.key"))),
        )
        && let Ok(pair) = Pair::parse(name, crt, key)
        && pair.renew > crate::now()
    {
        return Ok(pair);
    }
    let dir = issuer_dir(root);
    let now = Utc::now();
    if !dir.exists() {
        let mut ca = CertificateParams::default();
        ca.distinguished_name.push(
            DnType::CommonName,
            format!("Arivo .test {}", crate::util::random_token(6)),
        );
        ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        ca.not_before = date(now - chrono::Duration::days(1));
        ca.not_after = date(now + chrono::Duration::days(3650));
        ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        let key = KeyPair::generate()?;
        let secret = key.serialize_pem();
        let issuer = CertifiedIssuer::self_signed(ca, key)?;
        let tmp = tempfile::Builder::new()
            .prefix("bootstrap-ca-")
            .tempdir_in(root)?;
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o700))?;
        write_atomic(&tmp.path().join("root.key"), secret, 0o600)?;
        write_atomic(&tmp.path().join("root.crt"), issuer.pem(), 0o600)?;
        fs::rename(tmp.path(), &dir)?;
    }
    let ca = authority(root)?;
    let pem = crate::runtime::read_limited(&dir.join("root.key"), 32 * 1024)
        .context("Нет закрытого ключа локального центра. Переключение остановлено")?;
    let key = if let Ok(key) = KeyPair::from_pem(std::str::from_utf8(&pem)?) {
        key
    } else {
        // Caddy may store an EC key in SEC1. The ring backend expects PKCS#8.
        // Keep the conversion in anonymous pipes, never on disk or in argv.
        use std::{io::Write, process::Stdio};
        let mut child = std::process::Command::new("/usr/bin/openssl")
            .env_clear()
            .args(["pkcs8", "-topk8", "-nocrypt"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        child
            .stdin
            .take()
            .context("Нет канала OpenSSL")?
            .write_all(&pem)?;
        let result = child.wait_with_output()?;
        ensure!(
            result.status.success(),
            "Нельзя использовать существующий центр .test. Переход отменён"
        );
        KeyPair::from_pem(std::str::from_utf8(&result.stdout)?)
            .context("Не поддерживается ключ локального центра")?
    };
    let issuer = Issuer::from_ca_cert_pem(&ca, key)?;
    let mut params = CertificateParams::new(vec![name.to_owned()])?;
    params.use_authority_key_identifier_extension = true;
    params.not_before = date(now - chrono::Duration::days(1));
    params.not_after = date(now + chrono::Duration::days(180));
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let leaf_key = KeyPair::generate()?;
    let cert = params.signed_by(&leaf_key, &issuer)?;
    let pair = Pair::parse(
        name,
        cert.pem().into_bytes(),
        leaf_key.serialize_pem().into_bytes(),
    )?;
    let (crt, _) = pair.save(&served)?;
    // Verify against the original trust anchor before the old proxy is stopped.
    let ok = std::process::Command::new("/usr/bin/openssl")
        .env_clear()
        .args(["verify", "-CAfile"])
        .arg(dir.join("root.crt"))
        .arg(&crt)
        .output()?
        .status
        .success();
    ensure!(
        ok,
        "Исходный центр .test не подтверждает сертификат. Проверьте пару CA и ключа"
    );
    fs::create_dir_all(index.parent().unwrap())?;
    write_atomic(&index, digest(&pair.chain), 0o600)?;
    Ok(pair)
}

// An expired leaf is not a fallback. A broken or unreadable active store,
// however, must stop a migration before touching the listener.
fn unexpired(name: &str, chain: Vec<u8>, key: Vec<u8>) -> Result<Option<Pair>> {
    let der = CertificateDer::from_pem_slice(&chain).context("Проверьте публичный сертификат")?;
    let (_, cert) = x509_parser::parse_x509_certificate(&der)
        .map_err(|_| anyhow::anyhow!("Проверьте сертификат {name}"))?;
    if cert.validity().not_after.timestamp() <= crate::now() {
        return Ok(None);
    }
    Ok(Some(Pair::parse(name, chain, key)?))
}
fn caddy_leaf(storage: &Path, name: &str) -> Result<Option<Pair>> {
    let dir = storage.join("certificates");
    if !dir.try_exists()? {
        return Ok(None);
    }
    let mut latest: Option<Pair> = None;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path().join(name);
        if !entry.file_type()?.is_dir() || !path.try_exists()? {
            continue;
        }
        ensure!(
            fs::symlink_metadata(&path)?.is_dir(),
            "Проверьте каталог сертификатов Caddy"
        );
        let crt = path.join(format!("{name}.crt"));
        if !crt.try_exists()? {
            continue;
        }
        let chain = crate::runtime::read_limited(&crt, 512 * 1024)?;
        let key = crate::runtime::read_limited(&path.join(format!("{name}.key")), 64 * 1024)?;
        if let Some(pair) = unexpired(name, chain, key)?
            && latest.as_ref().is_none_or(|v| pair.expires > v.expires)
        {
            latest = Some(pair);
        }
    }
    Ok(latest)
}

fn issued_by_traefik(path: &Path, all: &BTreeMap<String, Route>) -> Result<BTreeMap<String, Pair>> {
    let mut out = BTreeMap::new();
    if !path.try_exists()? {
        return Ok(out);
    }
    let raw = crate::runtime::read_limited(path, 32 * 1024 * 1024)?;
    if raw.is_empty() {
        return Ok(out);
    }
    let doc: Value =
        serde_json::from_slice(&raw).context("Проверьте хранилище сертификатов Traefik")?;
    let value = &doc["arivo"]["Certificates"];
    if value.is_null() {
        return Ok(out);
    }
    for e in value.as_array().context("Повреждено хранилище Traefik")? {
        let Some(name) = e["domain"]["main"].as_str() else {
            continue;
        };
        if !all
            .get(name)
            .is_some_and(|r| r.enabled && !r.external && !r.tcp)
        {
            continue;
        }
        let cert = STANDARD.decode(crate::util::field(e, "certificate"))?;
        let key = STANDARD.decode(crate::util::field(e, "key"))?;
        if let Some(pair) = unexpired(name, cert, key)?
            && out
                .get(name)
                .is_none_or(|v: &Pair| pair.expires > v.expires)
        {
            out.insert(name.to_owned(), pair);
        }
    }
    Ok(out)
}

fn imported(root: &Path, name: &str) -> Result<Option<Pair>> {
    let index = root.join("gateway-public").join("by-domain").join(name);
    if !index.try_exists()? {
        return Ok(None);
    }
    let hash = fs::read_to_string(index)?;
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "Неверная запись сертификата {name}"
    );
    let served = root.join("served");
    let chain = crate::runtime::read_limited(&served.join(format!("{hash}.crt")), 512 * 1024)?;
    ensure!(digest(&chain) == hash, "Повреждён сертификат {name}");
    unexpired(
        name,
        chain,
        crate::runtime::read_limited(&served.join(format!("{hash}.key")), 64 * 1024)?,
    )
}

pub fn certificates(
    root: &Path,
    engine: Engine,
    all: &BTreeMap<String, Route>,
) -> Result<Certificates> {
    select_certificates(root, engine, all, false)
}

/// Before switching, every currently served public name must have a usable
/// pair. A missing pair is normal only during first-time domain registration.
pub(crate) fn select_certificates(
    root: &Path,
    engine: Engine,
    all: &BTreeMap<String, Route>,
    switching: bool,
) -> Result<Certificates> {
    let mut certs = Certificates::new();
    let mut traefik = if all.values().any(|r| {
        r.enabled && !r.external && !r.tcp && !r.host.starts_with(':') && !r.host.ends_with(".test")
    }) {
        issued_by_traefik(Path::new(crate::traefik::ACME), all)?
    } else {
        BTreeMap::new()
    };
    for route in all
        .values()
        .filter(|r| r.enabled && !r.external && !r.tcp && !r.host.starts_with(':'))
    {
        let name = crate::util::hostname(&route.host)?;
        if name.ends_with(".test") {
            if engine == Engine::Traefik || root.join("gateway-ca").exists() {
                let pair = local(root, name)?;
                certs.insert(name.to_owned(), pair.save(&root.join("served"))?);
            }
            continue;
        }
        let ca = caddy_leaf(Path::new(CADDY_STORAGE), name)?;
        let tr = traefik.remove(name);
        let (old, native) = if engine == Engine::Traefik {
            (ca, tr)
        } else {
            (tr, ca)
        };
        let carried = old
            .into_iter()
            .chain(imported(root, name)?)
            .max_by_key(|pair| pair.expires);
        ensure!(
            !switching || carried.is_some() || native.is_some(),
            "Нет действующего сертификата для {name}. Проверьте HTTPS до переключения"
        );
        if let Some(leaf) = carried
            && native.is_none_or(|v| v.expires < leaf.expires)
        {
            // Keep serving even after entering the renewal window. Removing
            // it now would expose a default certificate during a CA outage.
            certs.insert(name.to_owned(), leaf.save(&root.join("served"))?);
        }
    }
    Ok(certs)
}

pub(crate) const TRANSFER_WEBROOT: &str = "/run/arivo-domain-challenges";

// Never edit either gateway's private ACME storage. Only a name already
// served by an imported certificate uses this handover account and HTTP-01.
async fn refresh_imports(root: &Path, certs: &Certificates) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let mut due = Vec::new();
    for (name, (crt, key)) in certs {
        if name.ends_with(".test") {
            continue;
        }
        let pair = Pair::parse(name, fs::read(crt)?, fs::read(key)?)?;
        if pair.renew <= crate::now() {
            due.push((pair.expires, name));
        }
    }
    if due.is_empty() {
        return Ok(());
    }
    due.sort_unstable();
    let state = root.join("gateway-public");
    fs::create_dir_all(state.join("by-domain"))?;
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700))?;
    let web = Path::new(TRANSFER_WEBROOT);
    if !web.try_exists()? {
        fs::create_dir(web)?;
    }
    let meta = fs::symlink_metadata(web)?;
    ensure!(
        meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o022 == 0,
        "Проверьте владельца каталога HTTP-01"
    );
    fs::set_permissions(web, fs::Permissions::from_mode(0o755))?;
    let (port, _) = routes::listener_ports()?;
    let directory = std::env::var("ARIVO_TRAEFIK_CA_SERVER")
        .unwrap_or_else(|_| instant_acme::LetsEncrypt::Production.url().to_owned());
    let ca = std::env::var_os("ARIVO_TRAEFIK_CA_CERT").map(PathBuf::from);
    ensure!(
        url::Url::parse(&directory)?.scheme() == "https",
        "Для ACME нужен HTTPS"
    );
    let mut failed = None;
    // Keep scheduled work bounded. Continue with other names on a DNS failure.
    for (expires, name) in due {
        let next = async {
            let (crt, key) =
                crate::cert::renew_import(&state, name, web, port, &directory, ca.as_deref())
                    .await?;
            let pair = Pair::parse(name, crt, key)?;
            ensure!(
                pair.expires > expires,
                "Новый сертификат {name} не продлевает срок действия"
            );
            pair.save(&root.join("served"))?;
            write_atomic(
                &state.join("by-domain").join(name),
                digest(&pair.chain),
                0o600,
            )
        };
        if let Err(e) = next.await {
            failed = Some(e.context(format!(
                "Не удалось продлить перенесённый сертификат {name}"
            )));
        }
    }
    if let Some(error) = failed {
        return Err(error);
    }
    Ok(())
}

const RENEW_TIMER: &str = "[Unit]
Description=Arivo gateway certificate renewal schedule
[Timer]
OnCalendar=hourly
RandomizedDelaySec=300
Persistent=true
[Install]
WantedBy=timers.target
";
const RENEW_UNIT: &str = "[Unit]
Description=Arivo managed gateway certificate renewal
After=network-online.target
[Service]
Type=oneshot
UMask=0077
TimeoutStartSec=180
ExecStart=/usr/local/bin/arivo gateway-renew
";
pub async fn schedule(keep: bool) -> Result<()> {
    let service = if keep {
        let bin = Path::new(RENEW_BIN);
        let src = Path::new("/usr/local/bin/arivo");
        if !src.exists() {
            return Ok(());
        }
        let origin = fs::canonicalize(src)?;
        ensure!(
            origin == src && src.is_file(),
            "Проверьте исполняемый файл Arivo"
        );
        if bin.try_exists()? {
            ensure!(
                fs::read(bin)? == fs::read(src)?,
                "Уже существует другое средство продления"
            )
        } else {
            write_atomic(bin, fs::read(src)?, 0o700)?;
        }
        write_atomic(
            &Path::new(crate::gateway::ROOT).join("renew.sha256"),
            digest(fs::read(bin)?),
            0o600,
        )?;
        RENEW_UNIT.replace("/usr/local/bin/arivo", RENEW_BIN)
    } else {
        RENEW_UNIT.to_string()
    };
    let mut changed = false;
    for (name, expected) in [(SERVICE, service.as_str()), (TIMER, RENEW_TIMER)] {
        if let Ok(old) = fs::read_to_string(name) {
            if old == expected {
                continue;
            }
            ensure!(
                old == RENEW_UNIT || old == RENEW_UNIT.replace("/usr/local/bin/arivo", RENEW_BIN),
                "Чужая служба продления сертификатов"
            );
        }
        write_atomic(Path::new(name), expected, 0o644)?;
        changed = true;
    }
    if changed {
        output(program("/usr/bin/systemctl").arg("daemon-reload"), 25, 8192).await?;
        output(
            program("/usr/bin/systemctl").args(["enable", "--now", "arivo-gateway-renew.timer"]),
            25,
            8192,
        )
        .await?;
    }
    Ok(())
}
pub async fn renew(root: &Path) -> Result<()> {
    ensure!(
        crate::install::root(),
        "Продление сертификатов выполняется от root"
    );
    let _guard = crate::runtime::lock(root)?;
    let table = routes::list(root)?;
    let engine = crate::gateway::engine(root)?;
    if engine != Engine::None
        && table
            .values()
            .any(|r| !r.external && r.enabled && !r.tcp && !r.host.starts_with(':'))
    {
        let certs = certificates(root, engine, &table)?;
        let refreshed = tokio::time::timeout(
            std::time::Duration::from_secs(110),
            refresh_imports(root, &certs),
        )
        .await;
        crate::gateway::apply(root, engine, &table).await?;
        refreshed
            .context("Истекло время проверки сертификатов. Следующая попытка по расписанию")??;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transferred_certificates_are_name_bound_and_corrupt_stores_block_migration() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let name = "app.example.org";
        let cert = rcgen::generate_simple_self_signed(vec![name.to_owned()])?;
        let chain = cert.cert.pem().into_bytes();
        let key = cert.signing_key.serialize_pem().into_bytes();
        let pair = unexpired(name, chain.clone(), key.clone())?.unwrap();
        let route = Route {
            host: name.into(),
            instance: "web:prod".into(),
            target: "127.0.0.1:8080".into(),
            paths: BTreeMap::new(),
            redirect_to: None,
            binding_port: None,
            tcp: false,
            external: false,
            enabled: true,
        };
        let mut routes = BTreeMap::from([(name.to_owned(), route)]);
        let path = root.join("acme.json");
        assert!(issued_by_traefik(&path, &routes)?.is_empty());
        fs::write(&path, "{")?;
        assert!(issued_by_traefik(&path, &routes).is_err());
        let data = serde_json::json!({"arivo":{"Certificates":[{"domain":{"main":name},"certificate":STANDARD.encode(&chain),"key":STANDARD.encode(&key)}]}});
        fs::write(&path, serde_json::to_vec(&data)?)?;
        assert_eq!(issued_by_traefik(&path, &routes)?[name].chain, chain);
        routes.get_mut(name).unwrap().tcp = true;
        assert!(issued_by_traefik(&path, &routes)?.is_empty());
        let folder = root.join("certificates").join("authority").join(name);
        fs::create_dir_all(&folder)?;
        fs::write(folder.join(format!("{name}.crt")), &chain)?;
        assert!(caddy_leaf(root, name).is_err());
        fs::write(folder.join(format!("{name}.key")), &key)?;
        assert_eq!(caddy_leaf(root, name)?.unwrap().chain, chain);
        assert!(imported(root, name)?.is_none());
        let served = root.join("served");
        let (certificate, _) = pair.save(&served)?;
        let index = root.join("gateway-public").join("by-domain");
        fs::create_dir_all(&index)?;
        fs::write(index.join(name), digest(&chain))?;
        assert_eq!(imported(root, name)?.unwrap().chain, chain);
        fs::write(index.join("other.example.org"), digest(&chain))?;
        assert!(imported(root, "other.example.org").is_err());
        write_atomic(&certificate, "damaged", 0o444)?;
        assert!(imported(root, name).is_err());
        Ok(())
    }
    #[test]
    fn issued_test_certificate_is_reused_and_the_root_is_not_exported_with_its_key() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        assert!(local(dir, "public.example.org").is_err());
        let pair = local(dir, "first.app.test")?;
        assert!(pair.expires > crate::now() + 30 * DAY);
        let other = local(dir, "first.app.test")?;
        assert_eq!(pair.chain, other.chain);
        assert!(Pair::parse("second.app.test", pair.chain, pair.key).is_err());
        let cert = authority(dir)?;
        assert!(cert.contains("BEGIN CERTIFICATE") && !cert.contains("PRIVATE KEY"));
        assert_ne!(local(dir, "second.app.test")?.chain, other.chain);
        assert_eq!(authority(dir)?, cert);
        assert!(caddy_leaf(dir, "not-provisioned.example")?.is_none());
        Ok(())
    }
}
