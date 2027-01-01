//! Caddy and Traefik keep their own native ACME accounts. During migration
//! a verified, still-valid public leaf can be served statically until renewal.
//! Local names share a trust anchor across switches; the issuer key never
//! leaves root's state directory or Caddy's original protected PKI.
use crate::{
    gateway::Engine,
    routes::{self, Route},
    traefik::Certificates,
    util::{digest, write_atomic},
};
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyPair, KeyUsagePurpose,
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
        let leaf = CertificateDer::from_pem_slice(&chain)
            .map_err(|e| crate::language::Msg("server.gateway.cert_read").because(e))?;
        let (_, cert) = x509_parser::parse_x509_certificate(&leaf).map_err(|_| {
            anyhow::anyhow!(crate::language::Text {
                key: "server.checks.certificate",
                args: serde_json::json!({"name": name.to_string()})
            })
        })?;
        let valid = cert.validity();
        let issued = valid.not_before.timestamp();
        let expires = valid.not_after.timestamp();
        ensure!(
            issued <= crate::now() && expires > crate::now(),
            crate::language::Text {
                key: "server.checks.invalid_cert",
                args: serde_json::json!({"name": name.to_string()})
            }
        );
        let matches = cert.subject_alternative_name()?.is_some_and(|ext| {
            ext.value.general_names.iter().any(
                |entry| matches!(entry,GeneralName::DNSName(n) if n.eq_ignore_ascii_case(name)),
            )
        });
        ensure!(
            matches,
            crate::language::Text {
                key: "server.checks.missing_name",
                args: serde_json::json!({"name": name.to_string()})
            }
        );
        let renew = expires - ((expires - issued) / 4).min(21 * DAY);
        let private = PrivateKeyDer::from_pem_slice(&key)
            .map_err(|e| crate::language::Msg("server.gateway.key_read").because(e))?;
        let signer = rustls::crypto::ring::sign::any_supported_type(&private)
            .map_err(|e| crate::language::Msg("server.gateway.cert_key").because(e))?;
        rustls::sign::CertifiedKey::new(vec![leaf.clone()], signer)
            .keys_match()
            .map_err(|e| crate::language::Msg("server.gateway.cert_pair").because(e))?;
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
        .map_err(|e| crate::language::Msg("server.gateway.test_ca").because(e))?;
    let pem = String::from_utf8(bytes)?;
    ensure!(
        !pem.contains("PRIVATE KEY") && pem.contains("BEGIN CERTIFICATE"),
        crate::language::Msg("server.gateway.check_test")
    );
    Ok(pem)
}

fn local(root: &Path, name: &str) -> Result<Pair> {
    crate::util::hostname(name)?;
    ensure!(
        name.ends_with(".test"),
        crate::language::Msg("server.gateway.test_only")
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
    let today = time::OffsetDateTime::now_utc()
        .date()
        .midnight()
        .assume_utc();
    if !dir.exists() {
        let mut ca = CertificateParams::default();
        ca.distinguished_name.push(
            DnType::CommonName,
            format!("Arivo .test {}", crate::util::random_token(6)),
        );
        ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        ca.not_before = today - time::Duration::days(1);
        ca.not_after = today + time::Duration::days(3650);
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
        .map_err(|e| crate::language::Msg("server.gateway.ca_key").because(e))?;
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
            .ok_or(crate::language::Msg("server.gateway.openssl_pipe"))?
            .write_all(&pem)?;
        let result = child.wait_with_output()?;
        ensure!(
            result.status.success(),
            crate::language::Msg("server.gateway.invalid_ca")
        );
        KeyPair::from_pem(std::str::from_utf8(&result.stdout)?)
            .map_err(|e| crate::language::Msg("server.gateway.ca_unsupported").because(e))?
    };
    let issuer = Issuer::from_ca_cert_pem(&ca, key)?;
    let mut params = CertificateParams::new(vec![name.to_owned()])?;
    params.use_authority_key_identifier_extension = true;
    params.not_before = today - time::Duration::days(1);
    params.not_after = today + time::Duration::days(180);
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
    ensure!(ok, crate::language::Msg("server.gateway.ca_pair"));
    fs::create_dir_all(index.parent().unwrap())?;
    write_atomic(&index, digest(&pair.chain), 0o600)?;
    Ok(pair)
}

// An expired leaf is not a fallback. A broken or unreadable active store,
// however, must stop a migration before touching the listener.
fn unexpired(name: &str, chain: Vec<u8>, key: Vec<u8>) -> Result<Option<Pair>> {
    let der = CertificateDer::from_pem_slice(&chain)
        .map_err(|e| crate::language::Msg("server.gateway.public_cert").because(e))?;
    let (_, cert) = x509_parser::parse_x509_certificate(&der).map_err(|_| {
        anyhow::anyhow!(crate::language::Text {
            key: "server.checks.certificate",
            args: serde_json::json!({"name": name.to_string()})
        })
    })?;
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
            crate::language::Msg("server.gateway.caddy_certs")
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
    let doc: Value = serde_json::from_slice(&raw)
        .map_err(|e| crate::language::Msg("server.gateway.traefik_store").because(e))?;
    let value = &doc["arivo"]["Certificates"];
    if value.is_null() {
        return Ok(out);
    }
    for e in value
        .as_array()
        .ok_or(crate::language::Msg("server.gateway.store_invalid"))?
    {
        let Some(name) = e["domain"]["main"].as_str() else {
            continue;
        };
        if !all
            .values()
            .any(|r| r.host == name && r.enabled && !r.external && r.terminates_tls())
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
        crate::language::Text {
            key: "server.checks.cert_record",
            args: serde_json::json!({"name": name.to_string()})
        }
    );
    let served = root.join("served");
    let chain = crate::runtime::read_limited(&served.join(format!("{hash}.crt")), 512 * 1024)?;
    ensure!(
        digest(&chain) == hash,
        crate::language::Text {
            key: "server.checks.damaged",
            args: serde_json::json!({"name": name.to_string()})
        }
    );
    unexpired(
        name,
        chain,
        crate::runtime::read_limited(&served.join(format!("{hash}.key")), 64 * 1024)?,
    )
}

// The plan and the executor use the same choice. The render path may
// persist PEM material. A preview only obtains names, expiry and action.
enum Selection {
    Native(Pair),
    Transfer(Pair),
    Missing,
}
fn public_sites<'a>(
    root: &Path,
    engine: Engine,
    all: &'a BTreeMap<String, Route>,
) -> Result<BTreeMap<&'a str, Selection>> {
    let mut selected = BTreeMap::new();
    let mut sites = all
        .values()
        .filter(|r| {
            r.enabled
                && !r.external
                && r.terminates_tls()
                && !r.host.starts_with(':')
                && !r.host.ends_with(".test")
        })
        .peekable();
    if sites.peek().is_none() {
        return Ok(selected);
    }
    let mut traefik = issued_by_traefik(Path::new(crate::traefik::ACME), all)?;
    for site in sites {
        let name = crate::util::hostname(&site.host)?;
        if selected.contains_key(name) {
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
            .max_by_key(|v| v.expires);
        let choice = match (native, carried) {
            (Some(current), Some(older)) if current.expires >= older.expires => {
                Selection::Native(current)
            }
            (_, Some(pair)) => Selection::Transfer(pair),
            (Some(pair), None) => Selection::Native(pair),
            (None, None) => Selection::Missing,
        };
        selected.insert(name, choice);
    }
    Ok(selected)
}
pub(crate) fn preview(
    root: &Path,
    engine: Engine,
    all: &BTreeMap<String, Route>,
    blockers: &mut Vec<crate::language::Text>,
) -> Vec<Value> {
    use serde_json::json;
    let Ok(values) = public_sites(root, engine, all) else {
        blockers.push(crate::language::Msg("server.network.storage").into());
        return vec![];
    };
    values.into_iter().map(|(name,choice)|{
        let (pair,transfer)=match choice {
            Selection::Missing=>{
                blockers.push(crate::language::Text {key:"server.network.no_cert",args:serde_json::json!({"name":name})});
                return json!({"host":name});
            }
            Selection::Native(pair)=>(pair,false),
            Selection::Transfer(pair)=>(pair,true),
        };
        json!({"host":name,"transfer":transfer,"expires":pair.expires,"renewal_due":pair.renew<=crate::now()})
    }).collect()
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
    for (name, selection) in public_sites(root, engine, all)? {
        match selection {
            Selection::Transfer(pair) => {
                // Keep serving the existing pair throughout renewal, even on a CA outage.
                certs.insert(name.to_owned(), pair.save(&root.join("served"))?);
            }
            Selection::Native(_) => (),
            Selection::Missing => ensure!(
                !switching,
                crate::language::Text {
                    key: "server.checks.valid",
                    args: serde_json::json!({"name": name.to_string()})
                }
            ),
        }
    }
    for route in all
        .values()
        .filter(|r| r.enabled && !r.external && r.terminates_tls() && r.host.ends_with(".test"))
    {
        let name = crate::util::hostname(&route.host)?;
        if !certs.contains_key(name)
            && (engine == Engine::Traefik || root.join("gateway-ca").exists())
        {
            let pair = local(root, name)?;
            certs.insert(name.to_owned(), pair.save(&root.join("served"))?);
        }
    }
    Ok(certs)
}

pub(crate) const TRANSFER_WEBROOT: &str = "/run/arivo-domain-challenges";

// Traefik independently renews *every* certificate in its native inventory
// on startup, even when another provider is serving a fresher certificate.
// Run only with the owned resolver stopped. Preserve the account, all other
// names and a root-only copy of the exact old inventory.
pub(crate) fn retire_superseded(root: &Path, path: &Path, certs: &Certificates) -> Result<()> {
    reconcile_store(root, path, certs, Path::new(CADDY_STORAGE))
}

fn reconcile_store(root: &Path, path: &Path, certs: &Certificates, storage: &Path) -> Result<()> {
    use std::{
        io::Write,
        os::unix::fs::{MetadataExt, fchown},
    };
    if !path.try_exists()? {
        return Ok(());
    }
    let dir = path
        .parent()
        .ok_or(crate::language::Msg("server.gateway.store_missing"))?;
    let meta = fs::symlink_metadata(path)?;
    let folder = fs::metadata(dir)?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.mode() & 0o777 == 0o600
            && meta.uid() == folder.uid()
            && meta.gid() == folder.gid()
            && folder.mode() & 0o077 == 0,
        crate::language::Msg("server.gateway.store_owner")
    );
    let bytes = crate::runtime::read_limited(path, 32 * 1024 * 1024)?;
    if bytes.is_empty() {
        return Ok(());
    }
    let mut store: Value = serde_json::from_slice(&bytes)?;
    let Some(entries) = store["arivo"]["Certificates"].as_array_mut() else {
        return Ok(());
    };
    let mut keep = Vec::with_capacity(entries.len());
    let count = entries.len();
    for entry in entries.drain(..) {
        let name = crate::util::field(&entry["domain"], "main");
        if crate::util::hostname(name).is_err() || name.ends_with(".test") {
            keep.push(entry);
            continue;
        }
        let visible = certs.get(name);
        // A stopped site, a detached name or an SNI-only service is absent
        // from the active table. Traefik still schedules its old entry.
        let replacement = match visible {
            Some((crt, key)) => Some(Pair::parse(name, fs::read(crt)?, fs::read(key)?)?),
            None => imported(root, name)?
                .into_iter()
                .chain(caddy_leaf(storage, name)?)
                .max_by_key(|p| p.expires),
        };
        let Some(newer) = replacement else {
            keep.push(entry);
            continue;
        };
        // Arivo only requests single-name certificates. Do not remove any
        // shared entry, malformed one or a pair which changed during handoff.
        ensure!(
            entry["domain"]["sans"].is_null()
                || entry["domain"]["sans"]
                    .as_array()
                    .is_some_and(Vec::is_empty),
            crate::language::Msg("server.gateway.shared_cert")
        );
        let native = unexpired(
            name,
            STANDARD.decode(crate::util::field(&entry, "certificate"))?,
            STANDARD.decode(crate::util::field(&entry, "key"))?,
        )?;
        if native.is_some_and(|v| v.expires >= newer.expires) {
            ensure!(
                visible.is_none(),
                crate::language::Msg("server.gateway.traefik_changed")
            );
            keep.push(entry);
        }
    }
    if keep.len() == count {
        return Ok(());
    }
    *entries = keep;
    let recovery = root.join("gateway-public").join("previous");
    fs::create_dir_all(&recovery)?;
    fs::set_permissions(&recovery, fs::Permissions::from_mode(0o700))?;
    write_atomic(&recovery.join(digest(&bytes)), &bytes, 0o600)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(&serde_json::to_vec(&store)?)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    fchown(temp.as_file(), Some(meta.uid()), Some(meta.gid()))?;
    temp.as_file().sync_all()?;
    ensure!(
        crate::runtime::read_limited(path, 32 * 1024 * 1024)? == bytes,
        crate::language::Msg("server.gateway.store_changed")
    );
    temp.persist(path)?;
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

// Only a name already served by an imported certificate uses this handover
// account and HTTP-01. The old certificate stays live throughout issuance.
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
        crate::language::Msg("server.gateway.challenge_owner")
    );
    fs::set_permissions(web, fs::Permissions::from_mode(0o755))?;
    let (port, _) = routes::listener_ports()?;
    let directory = std::env::var("ARIVO_TRAEFIK_CA_SERVER")
        .unwrap_or_else(|_| instant_acme::LetsEncrypt::Production.url().to_owned());
    let ca = std::env::var_os("ARIVO_TRAEFIK_CA_CERT").map(PathBuf::from);
    ensure!(
        url::Url::parse(&directory)?.scheme() == "https",
        crate::language::Msg("server.gateway.acme_https")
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
                crate::language::Text {
                    key: "server.checks.expiry",
                    args: serde_json::json!({"name": name.to_string()})
                }
            );
            pair.save(&root.join("served"))?;
            write_atomic(
                &state.join("by-domain").join(name),
                digest(&pair.chain),
                0o600,
            )
        };
        if let Err(e) = next.await {
            failed = Some(
                crate::language::Text {
                    key: "server.network.renew",
                    args: serde_json::json!({"name":name}),
                }
                .because(e),
            );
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
            crate::language::Msg("server.gateway.binary")
        );
        if bin.try_exists()? {
            ensure!(
                fs::read(bin)? == fs::read(src)?,
                crate::language::Msg("server.gateway.other_renewal")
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
    ensure_schedule(Path::new(SERVICE), Path::new(TIMER), &service).await
}

async fn ensure_schedule(unit: &Path, timer: &Path, service: &str) -> Result<()> {
    use crate::gateway::units;
    let mut changed = false;
    for (name, expected) in [(unit, service), (timer, RENEW_TIMER)] {
        if routes::trusted_file(name)? {
            let old = fs::read_to_string(name)?;
            if old == expected {
                continue;
            }
            ensure!(
                name == unit
                    && (old == RENEW_UNIT
                        || old == RENEW_UNIT.replace("/usr/local/bin/arivo", RENEW_BIN)),
                crate::language::Msg("server.gateway.foreign_renewal")
            );
        }
        write_atomic(name, expected, 0o644)?;
        changed = true;
    }
    // A previous invocation may have written the files but failed either
    // activation step. Identical bytes are not evidence of a working timer.
    if changed || !units::renewal_ready().await.unwrap_or(false) {
        units::control(&["daemon-reload"]).await?;
        units::control(&["enable", "--now", units::TIMER]).await?;
        ensure!(
            units::renewal_ready().await?,
            crate::language::Msg("server.gateway.timer")
        );
    }
    Ok(())
}
pub async fn renew(root: &Path) -> Result<()> {
    ensure!(
        crate::install::root(),
        crate::language::Msg("server.gateway.renew_root")
    );
    let _guard = crate::runtime::lock(root)?;
    let table = routes::list(root)?;
    let engine = crate::gateway::engine(root)?;
    if engine != Engine::None
        && table
            .values()
            .any(|r| !r.external && r.enabled && r.terminates_tls() && !r.host.starts_with(':'))
    {
        let certs = certificates(root, engine, &table)?;
        let refreshed = tokio::time::timeout(
            std::time::Duration::from_secs(110),
            refresh_imports(root, &certs),
        )
        .await;
        crate::gateway::apply(root, engine, &table).await?;
        refreshed.map_err(|e| crate::language::Msg("server.gateway.cert_timeout").because(e))??;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_network_diagnostic_hides_certificate_data() -> Result<()> {
        let home = tempfile::tempdir()?;
        fs::create_dir(home.path().join("gateway-ca"))?;
        let missing = authority(home.path()).unwrap_err();
        let invalid = Pair::parse(
            "hidden.domain.invalid",
            b"private marker".to_vec(),
            b"private key".to_vec(),
        )
        .err()
        .unwrap();
        for (error, key) in [
            (missing, "server.gateway.test_ca"),
            (invalid, "server.gateway.cert_read"),
        ] {
            let response = crate::problem::executor_reply(&error);
            assert_eq!(response["presentation"]["key"], key);
            assert_eq!(response["presentation"]["args"], serde_json::json!({}));
            for secret in [
                "private marker",
                "private key",
                "hidden.domain.invalid",
                home.path().to_str().unwrap(),
            ] {
                assert!(!response.to_string().contains(secret));
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn renewal_retains_retry_after_partial_unit_install_and_checks_both_states() -> Result<()>
    {
        use crate::gateway::units;
        for failure in ["fail-reload", "fail-enable", "skip-enable"] {
            let temp = tempfile::tempdir()?;
            let root = temp.path();
            let service = root.join("arivo-gateway-renew.service");
            let timer = root.join(units::TIMER);
            fs::write(root.join("systemctl.sh"), units::SCRIPT)?;
            fs::write(root.join(failure), "")?;
            units::FIXTURE
                .scope(root.into(), async {
                    assert!(ensure_schedule(&service, &timer, RENEW_UNIT).await.is_err());
                    assert_eq!(fs::read_to_string(&service)?, RENEW_UNIT);
                    assert_eq!(fs::read_to_string(&timer)?, RENEW_TIMER);
                    ensure_schedule(&service, &timer, RENEW_UNIT).await?;
                    assert!(units::renewal_ready().await?);
                    for marker in [
                        "arivo-gateway-renew.timer.enabled",
                        "arivo-gateway-renew.timer.active",
                    ] {
                        fs::remove_file(root.join(marker))?;
                        ensure_schedule(&service, &timer, RENEW_UNIT).await?;
                        assert!(units::renewal_ready().await?);
                    }
                    fs::write(root.join("arivo-gateway-renew.service.stale"), "")?;
                    ensure_schedule(&service, &timer, RENEW_UNIT).await?;
                    assert!(units::renewal_ready().await?);
                    let before = fs::read_to_string(root.join("calls"))?
                        .matches("daemon-reload")
                        .count();
                    assert_eq!(before, 5);
                    ensure_schedule(&service, &timer, RENEW_UNIT).await?;
                    assert_eq!(
                        before,
                        fs::read_to_string(root.join("calls"))?
                            .matches("daemon-reload")
                            .count()
                    );
                    Ok::<_, anyhow::Error>(())
                })
                .await?;
        }
        Ok(())
    }

    #[test]
    fn returning_to_traefik_archives_only_the_older_single_name_and_preserves_the_account()
    -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let store = root.join("native");
        fs::create_dir(&store)?;
        fs::set_permissions(&store, fs::Permissions::from_mode(0o700))?;
        let path = store.join("acme.json");
        let host = "app.example.org";
        let make = |days: i64| -> Result<Pair> {
            let mut params = CertificateParams::new(vec![host.to_owned()])?;
            params.not_before = time::OffsetDateTime::now_utc() - time::Duration::days(1);
            params.not_after = time::OffsetDateTime::now_utc() + time::Duration::days(days);
            let key = KeyPair::generate()?;
            let cert = params.self_signed(&key)?;
            Pair::parse(
                host,
                cert.pem().into_bytes(),
                key.serialize_pem().into_bytes(),
            )
        };
        let stale = make(3)?;
        let newest = make(45)?;
        let entry = serde_json::json!({"domain":{"main":host},"certificate":STANDARD.encode(&stale.chain),"key":STANDARD.encode(&stale.key),"Store":"default"});
        let unrelated = serde_json::json!({"domain":{"main":"other.example.org"},"marker":true});
        let doc = serde_json::json!({"arivo":{"Account":{"marker":1},"Certificates":[entry,unrelated]},"other":{"unchanged":true}});
        let bytes = serde_json::to_vec(&doc)?;
        write_atomic(&path, &bytes, 0o600)?;
        retire_superseded(root, &store.join("absent.json"), &Certificates::new())?;
        let mut certs = Certificates::new();
        certs.insert(host.into(), stale.save(&root.join("served"))?);
        assert!(reconcile_store(root, &path, &certs, root).is_err());
        assert_eq!(fs::read(&path)?, bytes);
        certs.insert(host.into(), newest.save(&root.join("served"))?);
        let mut shared = doc.clone();
        shared["arivo"]["Certificates"][0]["domain"]["sans"] =
            serde_json::json!(["www.example.org"]);
        let shared = serde_json::to_vec(&shared)?;
        write_atomic(&path, &shared, 0o600)?;
        assert!(reconcile_store(root, &path, &certs, root).is_err());
        assert_eq!(fs::read(&path)?, shared);
        write_atomic(&path, &bytes, 0o600)?;
        reconcile_store(root, &path, &certs, root)?;
        let after = fs::read(&path)?;
        let actual: Value = serde_json::from_slice(&after)?;
        let mut expected = doc;
        expected["arivo"]["Certificates"]
            .as_array_mut()
            .unwrap()
            .remove(0);
        assert_eq!(actual, expected);
        let backup = root.join("gateway-public/previous").join(digest(&bytes));
        assert_eq!(fs::read(&backup)?, bytes);
        for file in [&path, &backup] {
            assert_eq!(fs::metadata(file)?.permissions().mode() & 0o777, 0o600);
        }
        reconcile_store(root, &path, &certs, root)?;
        assert_eq!(fs::read(&path)?, after);
        assert_eq!(fs::read_dir(backup.parent().unwrap())?.count(), 1);
        // The same domain is paused or converted to TCP-only before
        // returning to Traefik. Do not renew its obsolete native record.
        write_atomic(&path, &bytes, 0o600)?;
        let hidden = Certificates::new();
        let indices = root.join("gateway-public/by-domain");
        fs::create_dir_all(&indices)?;
        write_atomic(&indices.join(host), digest(&stale.chain), 0o600)?;
        reconcile_store(root, &path, &hidden, root)?;
        assert_eq!(fs::read(&path)?, bytes);
        write_atomic(&indices.join(host), digest(&newest.chain), 0o600)?;
        reconcile_store(root, &path, &hidden, root)?;
        assert_eq!(fs::read(&path)?, after);
        assert!(imported(root, host)?.is_some());
        Ok(())
    }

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
            editor: None,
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
