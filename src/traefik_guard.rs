//! A stale saved dynamic file must not forward to a different process if a
//! private systemd socket fails to bind at boot. Drop just the unavailable
//! services before Traefik starts and request a normal discovery pass.
use super::*;
use crate::{gateway, language::Msg, route_guard};
use std::collections::BTreeSet;

const PREFIX: &str = "guard-";
pub(super) fn service(route: &Route, id: &str) -> String {
    match route
        .editor
        .as_deref()
        .and_then(|r| r.spec.target.strip_prefix("grant:"))
    {
        Some(grant) => format!("{PREFIX}{grant}-{id}"),
        None => id.to_owned(),
    }
}

fn protected(rules: &Value) -> BTreeSet<String> {
    ["http", "tcp", "udp"]
        .into_iter()
        .flat_map(|p| rules[p]["services"].as_object().into_iter().flatten())
        .filter_map(|(name, _)| name.strip_prefix(PREFIX)?.get(..36).map(str::to_owned))
        .collect()
}

pub(super) fn restrict(
    rules: &mut Value,
    allowed: &BTreeSet<(String, String, SocketAddr)>,
) -> bool {
    let mut changed = false;
    for protocol in ["http", "tcp", "udp"] {
        let Some(section) = rules.get_mut(protocol).and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(services) = section.get_mut("services").and_then(Value::as_object_mut) else {
            continue;
        };
        let mut removed = BTreeSet::new();
        services.retain(|name, item| {
            let Some(grant) = name.strip_prefix(PREFIX) else {
                return true;
            };
            let servers = &item["loadBalancer"]["servers"];
            let http = protocol == "http";
            let addr = if http {
                servers[0]["url"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("http://"))
            } else {
                servers[0]["address"].as_str()
            };
            let ok = servers.as_array().is_some_and(|a| a.len() == 1)
                && grant.get(..36).is_some_and(|id| {
                    addr.and_then(|s| s.parse::<SocketAddr>().ok())
                        .is_some_and(|a| {
                            allowed.contains(&(
                                id.to_owned(),
                                if http {
                                    "tcp".to_owned()
                                } else {
                                    protocol.to_owned()
                                },
                                a,
                            ))
                        })
                });
            if !ok {
                removed.insert(name.clone());
            }
            ok
        });
        if removed.is_empty() {
            continue;
        }
        changed = true;
        if services.is_empty() {
            section.remove("services");
        }
        if let Some(routers) = section.get_mut("routers").and_then(Value::as_object_mut) {
            routers.retain(|_, router| {
                if !router["service"]
                    .as_str()
                    .is_some_and(|s| removed.contains(s))
                {
                    return true;
                }
                // Keep the path claimed. An unrelated application must not
                // inherit requests intended for a temporarily blocked service.
                if protocol == "http" {
                    router["service"] = json!("noop@internal");
                    return true;
                }
                false
            });
            if routers.is_empty() {
                section.remove("routers");
            }
        }
        if section.is_empty() {
            rules.as_object_mut().unwrap().remove(protocol);
        }
    }
    changed
}

pub(super) async fn limit(rules: &mut Value, root: &Path) -> Result<bool> {
    let names = protected(rules);
    if names.is_empty() {
        return Ok(false);
    }
    let mut allowed = BTreeSet::new();
    if crate::local_policy::route_targets_enabled()
        && let Ok(grants) = route_guard::load(root)
    {
        let _ = tokio::time::timeout(Duration::from_secs(8), async {
            for id in names {
                if let Some(grant) = grants.get(&id)
                    && route_guard::listening(grant).await
                {
                    allowed.insert((
                        id,
                        grant.protocol.clone(),
                        SocketAddr::from((Ipv4Addr::LOCALHOST, grant.listen)),
                    ));
                }
            }
        })
        .await;
    }
    Ok(restrict(rules, &allowed))
}

pub(crate) async fn check_guards() -> Result<()> {
    ensure!(
        crate::install::root() && owned_unit(),
        Msg("server.gateway.unit_owner")
    );
    let root = Path::new(gateway::ROOT);
    let path = Path::new(DYNAMIC);
    ensure!(
        crate::routes::trusted_file(path)?,
        Msg("server.gateway.unit_owner")
    );
    let mut rules = serde_json::from_slice(&crate::runtime::read_limited(path, 16 * 1024 * 1024)?)?;
    if limit(&mut rules, root).await? {
        crate::routes::guard_start(root)?;
        write_atomic(&root.join(crate::routes::REFRESH), b"1", 0o600)?;
        write_atomic(path, serde_json::to_vec(&rules)?, 0o444)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_guard_cannot_be_substituted_at_boot_and_other_sites_are_untouched() {
        let id = uuid::Uuid::new_v4().to_string();
        let name = format!("guard-{id}-site");
        let mut rules = json!({"http":{"routers":{"app":{"service":"app"},"external":{"service":name}},
            "services":{"app":{"loadBalancer":{"servers":[{"url":"http://127.0.0.1:8080"}]}},
            (name.clone()):{"loadBalancer":{"servers":[{"url":"http://127.0.0.1:29001"}]}}}},
            "udp":{"routers":{"dns":{"service":name}},"services":{(name.clone()):{"loadBalancer":{"servers":[{"address":"127.0.0.1:29002"}]}}}}});
        assert_eq!(protected(&rules), BTreeSet::from([id.clone()]));
        let allowed = BTreeSet::from([(id, "tcp".to_string(), "127.0.0.1:29001".parse().unwrap())]);
        assert!(restrict(&mut rules, &allowed));
        assert!(rules.get("udp").is_none());
        assert_eq!(rules["http"]["routers"]["external"]["service"], name);
        assert!(restrict(&mut rules, &BTreeSet::new()));
        assert_eq!(
            rules["http"]["routers"]["external"]["service"],
            "noop@internal"
        );
        assert_eq!(rules["http"]["routers"]["app"]["service"], "app");
        assert!(rules["http"]["services"].get(&name).is_none());
        assert!(!restrict(&mut rules, &BTreeSet::new()));
    }
}
