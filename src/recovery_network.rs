//! Verification-only recipes. Rebuild the data-bearing process from a fixed
//! command, never run a saved Compose service or publish its original sockets.
use super::*;
use std::net::{Ipv4Addr, SocketAddr};

const UNPROVEN: crate::language::Msg = crate::language::Msg("server.backup.unproven");

pub(super) enum Check {
    Headscale,
    AdGuard,
    Outline {
        token: String,
        cert: String,
        key: String,
    },
}

impl Check {
    pub(super) fn for_template(id: &str) -> Result<Option<Self>> {
        Ok(Some(match id {
            "headscale" => Self::Headscale,
            "adguard-home" => Self::AdGuard,
            "outline" => {
                let identity = rcgen::generate_simple_self_signed(vec!["restore.test".into()])?;
                Self::Outline {
                    token: crate::util::random_token(30),
                    cert: identity.cert.pem(),
                    key: identity.signing_key.serialize_pem(),
                }
            }
            _ => return Ok(None),
        }))
    }

    /// The encrypted archive has to match this executor's own release
    /// receipt. After release cleanup only authenticated immutable registry
    /// digests can replace that evidence. Never resolve a mutable tag.
    fn identities(
        &self,
        root: &Path,
        dir: &Path,
        item: &Deployment,
        model: &Value,
        images: &BTreeMap<String, String>,
    ) -> Result<Vec<(String, String)>> {
        let cfg = &item.config;
        ensure!(
            item.runtime.release.len() == 32
                && item.runtime.release.bytes().all(|c| c.is_ascii_hexdigit()),
            UNPROVEN
        );
        let release = runtime::control_dir(root, item);
        let source = regular(dir, "source.yaml", 512 * 1024)?;
        ensure!(
            cfg.template_hash == digest(&source) && crate::recipes::bytes(cfg)?.as_ref() == source,
            UNPROVEN
        );
        let receipt = release.try_exists()?;
        // A historical built-in document from the archive alone cannot
        // replace this host's independent proof for a network template.
        ensure!(receipt || cfg.installed_source.is_none(), UNPROVEN);
        if receipt {
            let actual: BTreeMap<String, String> = serde_json::from_slice(
                &regular(&release, "compose-images.json", 65536)
                    .map_err(|e| UNPROVEN.because(e))?,
            )
            .map_err(|e| UNPROVEN.because(e))?;
            ensure!(
                actual == *images
                    && regular(&release, "template.yaml", 512 * 1024)
                        .map_err(|e| UNPROVEN.because(e))?
                        == source,
                UNPROVEN
            );
        }
        let services = model["services"].as_object().ok_or(UNPROVEN)?;
        ensure!(
            services.len() == images.len()
                && images.contains_key("app")
                && if matches!(self, Self::AdGuard) {
                    images.len() == 2 && images.contains_key("dns")
                } else {
                    images.len() == 1
                },
            UNPROVEN
        );
        let mut refs = Vec::new();
        for (name, id) in images {
            ensure!(crate::versions::image_id(id), UNPROVEN);
            let image = field(services.get(name).ok_or(UNPROVEN)?, "image");
            let reference = if receipt {
                id.clone()
            } else {
                let (repo, sha) = image.split_once('@').ok_or(UNPROVEN)?;
                ensure!(crate::versions::image_id(sha), UNPROVEN);
                let (repo, _) = repo.split_once(':').ok_or(UNPROVEN)?;
                format!("{repo}@{sha}")
            };
            refs.push((reference, id.clone()));
        }
        Ok(refs)
    }

    pub(super) async fn prepare(
        &self,
        root: &Path,
        dir: &Path,
        item: &Deployment,
        model: &mut Value,
        images: &mut BTreeMap<String, String>,
    ) -> Result<()> {
        for (reference, id) in self.identities(root, dir, item, model, images)? {
            ensure!(
                docker(&["image", "inspect", "--format", "{{.Id}}", "--", &reference])
                    .await
                    .map_err(|e| UNPROVEN.because(e))?
                    == id,
                UNPROVEN
            );
        }
        *model = self.isolated(dir, item)?;
        // The ACL gateway has no data. Verify its image but never start it.
        images.retain(|name, _| name == "app");
        Ok(())
    }

    fn isolated(&self, dir: &Path, item: &Deployment) -> Result<Value> {
        let mut service =
            json!({"logging":{"driver":"none"},"security_opt":["no-new-privileges:true"]});
        match self {
            Self::Headscale => {
                use std::io::Read;
                let db = dir.join("volumes/data/db.sqlite");
                ensure!(
                    db.canonicalize()? == db && fs::symlink_metadata(&db)?.is_file(),
                    crate::language::Msg("server.backup.headscale_db")
                );
                let mut header = [0; 16];
                fs::File::open(&db)?.read_exact(&mut header)?;
                ensure!(
                    &header == b"SQLite format 3\0"
                        && !regular(dir, "volumes/data/noise_private.key", 65536)?.is_empty(),
                    crate::language::Msg("server.backup.headscale_data")
                );
                service["entrypoint"] = json!(["/ko-app/headscale"]);
                service["command"] = json!(["serve"]);
                service["volumes"] = json!(["data:/var/lib/headscale"]);
            }
            Self::AdGuard => {
                let path = dir.join("volumes/settings");
                ensure!(
                    path.canonicalize()? == path && fs::symlink_metadata(&path)?.is_dir(),
                    crate::language::Msg("server.backup.adguard")
                );
                // An absent config must never fall back to an installer.
                let bytes = regular(&path, "AdGuardHome.yaml", 4 * 1024 * 1024)?;
                crate::network_templates::existing_settings(&bytes)?;
                service["entrypoint"] = json!(["/opt/adguardhome/AdGuardHome"]);
                service["command"] = json!([
                    "--no-check-update",
                    "-c",
                    "/opt/adguardhome/conf/AdGuardHome.yaml",
                    "-w",
                    "/opt/adguardhome/work"
                ]);
                service["volumes"] = json!([
                    "settings:/opt/adguardhome/conf",
                    "work:/opt/adguardhome/work"
                ]);
            }
            Self::Outline { token, .. } => {
                use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
                let cert = CertificateDer::from_pem_slice(&regular(dir, "outline.crt", 65536)?)?;
                ensure!(
                    digest(cert.as_ref()).eq_ignore_ascii_case(&item.runtime.outline_fingerprint),
                    crate::language::Msg("server.backup.outline_cert")
                );
                let key = PrivateKeyDer::from_pem_slice(&regular(dir, "outline.key", 65536)?)?;
                let signer = rustls::crypto::ring::sign::any_supported_type(&key)?;
                rustls::sign::CertifiedKey::new(vec![cert], signer)
                    .keys_match()
                    .map_err(|e| crate::language::Msg("server.backup.outline_key").because(e))?;
                let settings: Value = serde_json::from_slice(&regular(
                    dir,
                    "volumes/state/shadowbox_server_config.json",
                    512 * 1024,
                )?)
                .map_err(|e| crate::language::Msg("server.backup.outline_settings").because(e))?;
                ensure!(
                    settings.is_object(),
                    crate::language::Msg("server.backup.outline_format")
                );
                service["entrypoint"] = json!(["/cmd.sh"]);
                service["command"] = json!([]);
                service["volumes"] = json!(["state:/state"]);
                service["environment"] = json!({"SB_PUBLIC_IP":"127.0.0.1","SB_STATE_DIR":"/state","SB_API_PORT":"9091",
                    "SB_API_PREFIX":token,"SB_CERTIFICATE_FILE":"/run/outline.crt","SB_PRIVATE_KEY_FILE":"/run/outline.key"});
            }
        }
        Ok(json!({"services":{"app":service}}))
    }

    /// Add only executor-generated configs after the common quarantine.
    pub(super) fn mounts(&self, work: &Path, model: &mut Value) -> Result<()> {
        match self {
            Self::Headscale => {
                let mut settings: Value =
                    serde_saphyr::from_str(include_str!("../templates/headscale/config.yaml"))?;
                settings["server_url"] = json!("https://restore.test");
                settings["derp"] = json!({"server":{"enabled":false},"urls":[],"paths":["/etc/headscale/local.yaml"],"auto_update_enabled":false});
                let map = "regions:\n  999:\n    regionid: 999\n    regioncode: lab\n    regionname: Local\n    nodes: []\n";
                model["configs"] =
                    json!({"control":{"content":settings.to_string()},"local":{"content":map}});
                model["services"]["app"]["configs"] = json!([{"source":"control","target":"/etc/headscale/config.yaml"},{"source":"local","target":"/etc/headscale/local.yaml"}]);
            }
            Self::Outline { cert, key, .. } => {
                write_atomic(&work.join("trial.crt"), cert, 0o600)?;
                write_atomic(&work.join("trial.key"), key, 0o600)?;
                model["configs"] =
                    json!({"cert":{"file":"./trial.crt"},"key":{"file":"./trial.key"}});
                model["services"]["app"]["configs"] = json!([{"source":"cert","target":"/run/outline.crt"},{"source":"key","target":"/run/outline.key"}]);
            }
            Self::AdGuard => {}
        }
        Ok(())
    }

    pub(super) async fn probe(&self, addr: Ipv4Addr, port: u16) -> Result<()> {
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3));
        let url = match self {
            Self::Headscale => format!("http://{addr}:{port}/health"),
            Self::AdGuard => format!("http://{addr}:{port}/control/status"),
            Self::Outline { token, cert, .. } => {
                builder = builder
                    .add_root_certificate(reqwest::Certificate::from_pem(cert.as_bytes())?)
                    .resolve("restore.test", SocketAddr::from((addr, port)));
                format!("https://restore.test:{port}/{token}/access-keys")
            }
        };
        let client = builder.build()?;
        for _ in 0..30 {
            if client.get(&url).send().await.is_ok_and(|r| match self {
                Self::AdGuard => matches!(r.status().as_u16(), 401 | 403),
                _ => r.status().is_success(),
            }) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        bail!(crate::language::Msg("server.backup.isolated"))
    }
}

#[cfg(test)]
#[path = "../tests/cases/recovery_network.rs"]
mod tests;
