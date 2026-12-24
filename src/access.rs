//! Changing the advertised address is a two-phase operation. Keep the old URL
//! viable until the owner has successfully signed in at the candidate origin.
use crate::{
    auth::{Auth, Grant},
    broker::Task,
    node::Node,
    util::{field, hostname, text},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, RwLock};

#[derive(Clone, Default, Deserialize, Serialize)]
struct Policy {
    mode: String,
    domain: String,
    pending: String,
}

#[derive(Clone)]
pub struct Access {
    primary: Arc<Vec<String>>,
    pub tls: bool,
    pub lan: Option<crate::lan::Info>,
    pub local_port: Option<u16>,
    current: Arc<RwLock<Policy>>,
    gate: Arc<tokio::sync::Mutex<()>>,
}
impl Access {
    pub async fn new(
        node: &Node,
        listen: SocketAddr,
        external: Option<String>,
        tls: bool,
        internal: Option<u16>,
        lan: Option<crate::lan::Info>,
    ) -> Result<Self> {
        let scheme = if tls { "https" } else { "http" };
        let mut origins = vec![];
        if !listen.ip().is_unspecified() {
            origins.push(format!("{scheme}://{listen}"))
        }
        if let Some(s) = external {
            let url = url::Url::parse(&s)?;
            ensure!(
                url.scheme() == "https"
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && url.username().is_empty()
                    && url.password().is_none(),
                "Expected HTTPS origin"
            );
            origins.push(url.origin().ascii_serialization());
        }
        ensure!(
            !origins.is_empty(),
            "Укажите --origin для внешнего адреса панели"
        );
        let primary = origins.iter().any(|o| o.starts_with("https://"));
        let local_port = if tls { internal } else { Some(listen.port()) };
        if let Some(port) = local_port {
            origins.push(format!("http://localhost:{port}"));
            origins.push(format!("http://127.0.0.1:{port}"));
        }
        let mut policy = node
            .db
            .load::<Policy>("access")
            .await?
            .unwrap_or_else(|| Policy {
                mode: if lan.is_some() {
                    "private"
                } else if primary {
                    "direct"
                } else {
                    "local"
                }
                .into(),
                ..Policy::default()
            });
        if policy.mode == "private" && !tls && lan.is_none() {
            policy.mode = "local".into();
        }
        Ok(Self {
            lan,
            primary: Arc::new(origins),
            tls,
            local_port,
            current: Arc::new(RwLock::new(policy)),
            gate: Default::default(),
        })
    }
    pub fn origin(&self, host: &str) -> Option<String> {
        let policy = self.current.read().ok()?;
        if policy.mode == "private" && self.lan.as_ref().is_some_and(|lan| lan.matches(host)) {
            return Some(format!("https://{host}"));
        }
        if !host.is_empty() && (host == policy.pending || host == policy.domain) {
            return Some(format!("https://{host}"));
        }
        self.primary
            .iter()
            .find(|o| {
                o.split_once("://")
                    .is_some_and(|(_, v)| v.eq_ignore_ascii_case(host))
            })
            .cloned()
    }
    pub fn permits(&self, host: &str, tls_listener: bool, peer: Option<IpAddr>) -> bool {
        let Ok(p) = self.current.read() else {
            return false;
        };
        if tls_listener {
            if let Some(lan) = &self.lan {
                return p.mode == "private"
                    && lan.matches(host)
                    && matches!(peer,Some(IpAddr::V4(ip)) if ip.is_private());
            }
            return match p.mode.as_str() {
                "direct" => true,
                "private" => peer.is_some_and(|ip| match ip {
                    IpAddr::V4(v) => v.is_private() || v.is_loopback(),
                    IpAddr::V6(v) => v.is_unique_local() || v.is_loopback(),
                }),
                _ => false,
            };
        }
        let local = self.local_port.is_some_and(|port| {
            host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
        });
        local
            || (!host.is_empty() && (host == p.pending || host == p.domain))
            || p.mode == "direct" && self.origin_unlocked(host)
    }
    fn origin_unlocked(&self, host: &str) -> bool {
        self.primary
            .iter()
            .any(|s| s.strip_prefix("https://") == Some(host))
    }
    pub async fn change(
        &self,
        node: &Node,
        auth: &Auth,
        grant: &Grant,
        op: &str,
        data: &Value,
    ) -> Result<Value> {
        let _lock = self.gate.lock().await;
        let mut p = self.current.read().unwrap().clone();
        if op == "access" {
            return Ok(
                json!({"mode":p.mode,"domain":p.domain,"pending":p.pending,"local_port":self.local_port,
                "direct":self.primary.iter().find(|s|s.starts_with("https://")),"tls":self.tls,"managed":node.broker.enabled(),"lan":self.lan}),
            );
        }
        let mut handoff = None;
        let mut manual = false;
        if op == "access-stage" {
            let name = hostname(text(data, "domain")?)?.to_string();
            ensure!(name != p.domain, "Этот домен уже используется");
            ensure!(self.local_port.is_some(), "Нужен локальный вход для прокси");
            p.pending = name.clone();
            let reply = node
                .broker
                .run(Task::PanelDomain {
                    active: p.domain.clone(),
                    pending: name.clone(),
                })
                .await?;
            manual = reply["external"] == true;
            handoff = Some(
                auth.create_handoff(grant, &format!("https://{name}"))
                    .await?,
            );
        } else if op == "access-confirm" {
            ensure!(
                !p.pending.is_empty() && grant.origin == format!("https://{}", p.pending),
                "Сначала войдите на новом домене"
            );
            let status = auth.status(&grant.origin).await?;
            ensure!(
                status["has_key"] == true || status["password"] == true,
                "Добавьте ключ доступа для нового домена"
            );
            p.domain = std::mem::take(&mut p.pending);
            p.mode = "domain".into();
            node.broker
                .run(Task::PanelDomain {
                    active: p.domain.clone(),
                    pending: String::new(),
                })
                .await?;
        } else if op == "access-mode" {
            let mode = field(data, "mode");
            match mode {
                "local" => ensure!(self.local_port.is_some(), "Локальный вход отключён"),
                "private" => ensure!(
                    self.tls || self.lan.is_some(),
                    "Для частного адреса требуется настроенный TLS"
                ),
                "direct" => ensure!(
                    self.primary.iter().any(|v| v.starts_with("https://")),
                    "Внешний HTTPS не настроен"
                ),
                "cancel" => (),
                _ => bail!("Неизвестный режим"),
            }
            if mode != "cancel" {
                if mode == "local" || mode == "private" {
                    ensure!(
                        grant.origin.starts_with("http://localhost:")
                            || grant.origin.starts_with("http://127.0.0.1:"),
                        "Подтвердите переключение в локальном сеансе через SSH"
                    );
                }
                p.mode = mode.into();
                p.domain.clear();
            }
            p.pending.clear();
            if node.broker.enabled() {
                node.broker
                    .run(Task::PanelDomain {
                        active: p.domain.clone(),
                        pending: String::new(),
                    })
                    .await?;
            }
        } else {
            bail!("Неизвестное действие")
        }
        node.db.save("access", &p).await?;
        *self.current.write().unwrap() = p.clone();
        crate::trace::Trace::reason(match op {
            "access-stage" => {
                "Владелец запросил новый адрес панели. До проверки работает прежний адрес"
            }
            "access-confirm" => "Владелец подтвердил вход на новом домене",
            _ => match field(data, "mode") {
                "cancel" => "Владелец отменил смену адреса панели",
                "local" => "Владелец оставил локальный вход через SSH",
                "private" => "Владелец ограничил доступ частной сетью",
                _ => "Владелец разрешил прямой вход по HTTPS",
            },
        });
        node.db
            .audit("security", "Изменены настройки входа в панель")
            .await?;
        if handoff.is_none() {
            auth.restrict_sessions(&grant.origin).await
        }
        Ok(json!({"code":handoff,"domain":p.pending,"external":manual,"port":self.local_port}))
    }
}

#[cfg(test)]
#[path = "../tests/cases/access.rs"]
mod scenarios;
