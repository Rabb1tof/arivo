//! The management prefix stays inside the broker. Connect only to the
//! container's verified loopback binding and the deployment's own certificate.
use super::*;
use reqwest::{Client, Method};
use rustls::pki_types::{CertificateDer, pem::PemObject};
use std::time::Duration;

pub(super) struct Server {
    client: Client,
    base: String,
    host: String,
    port: u16,
}

impl Server {
    pub(super) fn connect(root: &Path, item: &Deployment) -> Result<Self> {
        let cert = runtime::read_limited(
            &runtime::control_dir(root, item).join("outline.crt"),
            32 * 1024,
        )
        .context(UNTRUSTED)?;
        let der = CertificateDer::from_pem_slice(&cert).context(UNTRUSTED)?;
        ensure!(
            digest(&der).eq_ignore_ascii_case(&item.runtime.outline_fingerprint),
            UNTRUSTED
        );
        let cfg = &item.config;
        let prefix = cfg.env.get("SB_API_PREFIX").context(UNTRUSTED)?;
        ensure!(
            (16..=128).contains(&prefix.len())
                && prefix
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
            UNTRUSTED
        );
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .tls_built_in_root_certs(false)
            .add_root_certificate(reqwest::Certificate::from_der(&der).context(UNTRUSTED)?)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(6))
            .build()
            .map_err(|e| crate::language::Msg("server.apps.outline_tls").because(e))?;
        Ok(Self {
            client,
            base: format!("https://127.0.0.1:{}/{prefix}", cfg.ports[2].host),
            host: cfg.env.get("PUBLIC_HOST").context(UNTRUSTED)?.clone(),
            port: cfg.ports[0].host,
        })
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        payload: Option<Value>,
        status: u16,
    ) -> Result<Value> {
        let reading = method == Method::GET;
        let failure = if reading { OFFLINE } else { UNKNOWN };
        let mut query = self.client.request(method, format!("{}/{path}", self.base));
        if let Some(data) = payload {
            query = query.json(&data);
        }
        // Never propagate an HTTP error object, URL or response body. All can
        // include the management credential or generated client passwords.
        let mut response = query.send().await.map_err(|_| anyhow::anyhow!(failure))?;
        ensure!(response.status().as_u16() == status, failure);
        if status == 204 {
            return Ok(Value::Null);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!(failure))?
        {
            ensure!(bytes.len() + chunk.len() <= 1024 * 1024, FORMAT);
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!(if reading { FORMAT } else { UNKNOWN }))
    }

    pub(super) async fn list(&self) -> Result<Inventory> {
        let (info, list) = tokio::try_join!(
            self.request(Method::GET, "server", None, 200),
            self.request(Method::GET, "access-keys", None, 200)
        )?;
        let mut result = Inventory::default();
        if info["portForNewAccessKeys"] != self.port
            || info["hostnameForAccessKeys"]
                .as_str()
                .is_some_and(|h| !h.eq_ignore_ascii_case(&self.host))
        {
            result.issue_blocked="Адрес или порт новых ключей отличается от настроек инстанса. Сверьте их в Outline Manager.".into();
        }
        for item in list["accessKeys"].as_array().context(FORMAT)? {
            let id = key_id(item)?;
            let name = field(item, "name");
            let password = field(item, "password");
            let label = if !password.is_empty() && name.contains(password) {
                ""
            } else {
                name
            };
            let mut row = Entry::new("key", id, label, "revoke-key");
            row.revision = digest(serde_json::to_vec(&(
                field(item, "password"),
                field(item, "accessUrl"),
                &item["port"],
            ))?);
            result.entries.push(row);
        }
        result.validate()?;
        Ok(result)
    }

    pub(super) async fn apply(
        &self,
        before: &Inventory,
        r: &Request,
    ) -> Result<Option<(String, Option<i64>)>> {
        if r.action == "revoke-key" {
            let id = &before.selected(r)?.id;
            self.request(Method::DELETE, &format!("access-keys/{id}"), None, 204)
                .await?;
            let after = self.list().await.context(UNKNOWN)?;
            ensure!(!after.entries.iter().any(|e| e.id == *id), UNKNOWN);
            return Ok(None);
        }
        ensure!(
            r.action == "issue-key" && before.issue_blocked.is_empty(),
            INVALID
        );
        let item = self
            .request(
                Method::POST,
                "access-keys",
                Some(json!({"name":r.name})),
                201,
            )
            .await?;
        let id = key_id(&item).context(UNKNOWN)?;
        ensure!(!before.entries.iter().any(|e| e.id == id), UNKNOWN);
        let credential = text(&item, "accessUrl").context(UNKNOWN)?;
        ensure!(
            credential.len() <= 4096
                && !credential
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control()),
            UNKNOWN
        );
        let url = url::Url::parse(credential).map_err(|_| anyhow::anyhow!(UNKNOWN))?;
        ensure!(
            url.scheme() == "ss"
                && !url.username().is_empty()
                && url
                    .host_str()
                    .is_some_and(|h| h.eq_ignore_ascii_case(&self.host))
                && url.port() == Some(self.port)
                && item["port"] == self.port,
            UNKNOWN
        );
        if item["name"] != r.name {
            self.request(
                Method::PUT,
                &format!("access-keys/{id}/name"),
                Some(json!({"name":r.name})),
                204,
            )
            .await?;
        }
        let after = self.list().await.context(UNKNOWN)?;
        let stamp = digest(serde_json::to_vec(&(
            field(&item, "password"),
            credential,
            &item["port"],
        ))?);
        ensure!(
            after
                .entries
                .iter()
                .any(|e| e.id == id && e.title == r.name && e.revision == stamp),
            UNKNOWN
        );
        Ok(Some((credential.into(), None)))
    }
}

fn key_id(item: &Value) -> Result<&str> {
    let id = field(item, "id");
    ensure!(
        (1..=128).contains(&id.len())
            && !matches!(id, "." | "..")
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
        FORMAT
    );
    Ok(id)
}
