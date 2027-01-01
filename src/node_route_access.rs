//! Browser-only controls for the selected Traefik node. Each assignment
//! must independently permit both the review and the requested mutation.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Rights {
    owner: bool,
    edit: bool,
    delete: bool,
}

impl Rights {
    fn delegated<'a>(policies: impl Iterator<Item = &'a Policy>, node: &str) -> Option<Self> {
        let mut rights = None;
        for policy in policies {
            let permits = |name| {
                permission::lookup("node", name)
                    .is_some_and(|op| policy.mode_for(op, node, "") == Mode::Allow)
            };
            if policy.permits(node, "") && permits("proxy") {
                let r = rights.get_or_insert(Self {
                    owner: false,
                    edit: false,
                    delete: false,
                });
                r.edit |= permits("route-save");
                r.delete |= permits("route-delete");
            }
        }
        rights
    }

    async fn current(s: &Web, g: &Grant, node: &str) -> Option<Self> {
        if *g.revoked.borrow() || g.expires <= crate::now() {
            return None;
        }
        if g.member.is_some() {
            let m = s.auth.current_member(g).await.ok()?;
            if m.role != "owner" {
                return Self::delegated(m.assignments().map(|(_, p)| p), node);
            }
        }
        Some(Self {
            owner: true,
            edit: true,
            delete: true,
        })
    }

    fn accepts(self, action: &str, data: &Value) -> bool {
        if action == "traefik-routes" {
            return true;
        }
        let payload = match action {
            "traefik-plan" | "traefik-apply" => data,
            "traefik-result" if data["dashboard"] == true => return self.owner,
            "traefik-result" => &data["payload"],
            _ => return false,
        };
        let change = &payload["change"];
        match field(change, "op") {
            "grant" | "revoke" => self.owner,
            "delete" => self.delete,
            "save" if change["rule"]["kind"] == "dashboard" => self.owner,
            "save" => self.edit,
            _ => false,
        }
    }
}

pub(in crate::api) async fn routes_read(s: &Web, g: &Grant, node: &str) -> bool {
    Rights::current(s, g, node).await.is_some()
}

pub(in crate::api) async fn routes_owner(s: &Web, g: &Grant) -> bool {
    Rights::current(s, g, "local")
        .await
        .is_some_and(|r| r.owner)
}

pub(in crate::api) async fn routes_request(
    s: &Web,
    g: &Grant,
    node: &str,
    action: &str,
    mut data: Value,
) -> Response {
    let Some(rights) = Rights::current(s, g, node)
        .await
        .filter(|r| r.accepts(action, &data))
    else {
        return error(StatusCode::FORBIDDEN, Msg("server.api.denied"));
    };
    let domain = s.access.canonical_domain();
    if action != "traefik-result" || data["dashboard"] != true {
        let target = if action == "traefik-result" {
            &mut data["payload"]
        } else {
            &mut data
        };
        let Some(object) = target.as_object_mut() else {
            return error(StatusCode::BAD_REQUEST, Msg("server.grant.json"));
        };
        // The panel decides the destination. An agent, browser, Host header
        // or query string cannot provide a URL, cookie or bearer credential.
        object.insert(
            "context".into(),
            json!({"node":node,"domain":domain,"owner":rights.owner}),
        );
    }
    if action == "traefik-apply" && data.get("request_id").is_none() {
        return error(StatusCode::BAD_REQUEST, Msg("server.operation.id"));
    }
    let reply = node_call(s, node, action, data).await;
    if Rights::current(s, g, node).await != Some(rights) {
        return unauthorized();
    }
    json_result(reply.and_then(|mut response| {
        ensure!(response.is_object(), Msg("server.node_routes.invalid"));
        if action == "traefik-routes" {
            response["can_edit"] = json!(rights.edit);
            response["can_delete"] = json!(rights.delete);
            response["can_dashboard"] = json!(rights.owner);
            response["can_grant"] = json!(rights.owner);
            response["panel_domain"] = json!(domain);
        }
        crate::netchange::present(action, &mut response);
        if action == "traefik-result"
            && let Some(reply) = response.get_mut("result")
        {
            crate::netchange::present("traefik-apply", reply);
        }
        Ok(response)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delegated_routes_need_a_single_full_node_assignment_and_never_grant_service_control()
    -> Result<()> {
        let policy = |operations: Value, project: &str, mode: &str| {
            serde_json::from_value::<Policy>(json!({
                "targets":[{"node":"local","project":project,"instance":""}],
                "operations":operations, "mode":mode
            }))
        };
        let all = json!(["node.proxy", "node.route-save", "node.route-delete"]);
        let project = policy(all.clone(), "shop", "allow")?;
        assert!(Rights::delegated([&project].into_iter(), "local").is_none());
        let observer = policy(json!(["node.proxy"]), "", "allow")?;
        let writer = policy(json!(["node.route-save"]), "", "allow")?;
        let ask = policy(all.clone(), "", "ask")?;
        let allowed = Rights::delegated([&observer, &writer, &ask].into_iter(), "local").unwrap();
        assert!(allowed.accepts("traefik-routes", &json!({})));
        let apply = json!({"change":{"op":"save","rule":{"kind":"http"}}});
        assert!(!allowed.accepts("traefik-apply", &apply));
        assert!(!allowed.accepts("traefik-result", &json!({"payload":apply})));
        let editor = policy(all, "", "allow")?;
        assert!(Rights::delegated([&editor].into_iter(), "remote").is_none());
        let allowed = Rights::delegated([&editor].into_iter(), "local").unwrap();
        assert!(allowed.accepts("traefik-apply", &apply));
        for change in [
            json!({"op":"save","rule":{"kind":"dashboard"}}),
            json!({"op":"grant"}),
            json!({"op":"revoke"}),
        ] {
            assert!(!allowed.accepts("traefik-plan", &json!({"change":change})));
        }
        assert!(!allowed.accepts("service-restart", &apply));
        assert!(!allowed.accepts("traefik-result", &json!({"dashboard":true,"payload":apply})));
        Ok(())
    }
}
