//! Headscale's in-container CLI uses the local control socket. Only the
//! verified container ID and public selectors are passed as process arguments.
use super::*;

pub(super) struct Cli<'a, F> {
    pub container: &'a str,
    pub execute: F,
}
impl<F: AsyncFn(&mut tokio::process::Command, u64, usize) -> Result<Vec<u8>>> Cli<'_, F> {
    async fn run(&self, args: &[&str]) -> Result<Value> {
        let raw = (self.execute)(
            program("/usr/bin/docker")
                .args([
                    "exec",
                    self.container,
                    "/ko-app/headscale",
                    "--config",
                    "/etc/headscale/config.yaml",
                    "--output",
                    "json",
                ])
                .args(args),
            6,
            1024 * 1024,
        )
        .await
        .map_err(|_| anyhow::anyhow!(OFFLINE))?;
        serde_json::from_slice(&raw).map_err(|_| anyhow::anyhow!(FORMAT))
    }

    pub(super) async fn list(&self) -> Result<Inventory> {
        let (users, keys, nodes) = tokio::try_join!(
            self.run(&["users", "list"]),
            self.run(&["preauthkeys", "list"]),
            self.run(&["nodes", "list"]),
        )?;
        parse(&users, &keys, &nodes)
    }

    pub(super) async fn apply(
        &self,
        before: &Inventory,
        r: &Request,
    ) -> Result<Option<(String, Option<i64>)>> {
        let mut issued = None;
        let (kind, id) = match r.action.as_str() {
            "add-user" => {
                let record = self
                    .run(&["users", "create", &r.name])
                    .await
                    .context(UNKNOWN)?;
                ensure!(record["name"] == r.name, UNKNOWN);
                ("user", number(&record).context(UNKNOWN)?)
            }
            "invite" => {
                let user = &before.selected(r)?.id;
                let record = self
                    .run(&[
                        "preauthkeys",
                        "create",
                        "--user",
                        user,
                        "--expiration",
                        "10m",
                    ])
                    .await
                    .context(UNKNOWN)?;
                let token = field(&record, "key");
                let expires = timestamp(&record["expiration"])
                    .context(UNKNOWN)?
                    .context(UNKNOWN)?;
                ensure!(
                    number(&record["user"]).context(UNKNOWN)? == *user
                        && record["reusable"] != true
                        && record["ephemeral"] != true
                        && (record["acl_tags"].is_null()
                            || record["acl_tags"].as_array().is_some_and(Vec::is_empty))
                        && record["used"] != true
                        && (now() + 540..=now() + 610).contains(&expires)
                        && token.starts_with("hskey-auth-")
                        && (24..=512).contains(&token.len())
                        && token
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c)),
                    UNKNOWN
                );
                issued = Some((token.to_owned(), Some(expires)));
                ("invite", number(&record).context(UNKNOWN)?)
            }
            "expire-invite" => {
                let key = &before.selected(r)?.id;
                self.run(&["preauthkeys", "expire", "--id", key])
                    .await
                    .context(UNKNOWN)?;
                ("invite", key.clone())
            }
            "disconnect" => {
                let node = &before.selected(r)?.id;
                self.run(&["nodes", "expire", "--identifier", node])
                    .await
                    .context(UNKNOWN)?;
                ("node", node.clone())
            }
            _ => bail!(INVALID),
        };
        let after = self.list().await.context(UNKNOWN)?;
        let found = after.entries.iter().find(|e| e.kind == kind && e.id == id);
        match r.action.as_str() {
            "add-user" => {
                ensure!(
                    found.is_some_and(|row| row.title == r.name)
                        && !before.entries.iter().any(|e| e.kind == kind && e.id == id),
                    UNKNOWN
                );
            }
            "invite" => {
                let user = &before.selected(r)?.id;
                ensure!(
                    found.is_some_and(|row| row.state == "active"
                        && row.owner.as_ref() == Some(user)
                        && row.expires == issued.as_ref().and_then(|v| v.1))
                        && !before.entries.iter().any(|e| e.kind == kind && e.id == id),
                    UNKNOWN
                );
            }
            _ => ensure!(found.is_some_and(|row| row.state == "expired"), UNKNOWN),
        }
        Ok(issued)
    }
}

fn number(item: &Value) -> Result<String> {
    let id = &item["id"];
    id.as_u64()
        .or_else(|| id.as_str()?.parse().ok())
        .filter(|v| *v > 0)
        .map(|v| v.to_string())
        .context(FORMAT)
}

fn timestamp(value: &Value) -> Result<Option<i64>> {
    if value.is_null() {
        return Ok(None);
    }
    let t = value["seconds"]
        .as_i64()
        .or_else(|| value.as_i64())
        .or_else(|| {
            time::OffsetDateTime::parse(
                value.as_str()?,
                &time::format_description::well_known::Rfc3339,
            )
            .ok()
            .map(|time| time.unix_timestamp())
        })
        .context(FORMAT)?;
    // An unset protobuf Timestamp sometimes represents Go's zero time.
    Ok((t != -62135596800).then_some(t))
}

fn subject(row: &Value) -> String {
    let name = field(&row["user"], "name");
    if safe_label(name) {
        name.into()
    } else {
        "Без имени пользователя".into()
    }
}

fn parse(users: &Value, keys: &Value, nodes: &Value) -> Result<Inventory> {
    let mut list = Inventory::default();
    for (kind, items) in [("user", users), ("invite", keys), ("node", nodes)] {
        // Encoding/json produces null for a nil slice in a successful CLI
        // reply. A failed command or an error object is never an empty list.
        if items.is_null() {
            continue;
        }
        for item in items.as_array().context(FORMAT)? {
            let id = number(item)?;
            let mut row = match kind {
                "user" => {
                    let mut row = Entry::new(kind, &id, field(item, "name"), "invite");
                    row.revision = digest(serde_json::to_vec(&(
                        field(item, "name"),
                        &item["created_at"],
                    ))?);
                    row
                }
                "invite" => {
                    let mut row = Entry::new(kind, &id, "", "expire-invite");
                    let reusable = item["reusable"] == true;
                    if !reusable
                        && item["ephemeral"] != true
                        && (item["acl_tags"].is_null()
                            || item["acl_tags"].as_array().is_some_and(Vec::is_empty))
                    {
                        row.owner = number(&item["user"]).ok();
                    }
                    row.expires = timestamp(&item["expiration"])?;
                    row.subject = format!(
                        "{} · {}",
                        subject(item),
                        if reusable {
                            "Многоразовое"
                        } else {
                            "Одно устройство"
                        }
                    );
                    if !reusable && item["used"] == true {
                        row.state = "used";
                        row.action = "";
                    }
                    row.revision = digest(serde_json::to_vec(&(
                        &item["user"]["id"],
                        &item["created_at"],
                        field(item, "key"),
                        &item["acl_tags"],
                        reusable,
                        &item["used"],
                    ))?);
                    row
                }
                _ => {
                    let title = item["given_name"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| field(item, "name"));
                    let mut row = Entry::new(kind, &id, title, "disconnect");
                    row.expires = timestamp(&item["expiry"])?;
                    row.subject = subject(item);
                    row.state = if item["online"] == true {
                        "online"
                    } else {
                        "offline"
                    };
                    row.revision = digest(serde_json::to_vec(&(
                        &item["user"]["id"],
                        &item["created_at"],
                        &item["machine_key"],
                        &item["node_key"],
                        &item["tags"],
                    ))?);
                    row
                }
            };
            if row.state != "used" && row.expires.is_some_and(|ts| ts <= now()) {
                row.state = "expired";
                row.action = "";
            }
            list.entries.push(row);
        }
    }
    list.validate()?;
    Ok(list)
}
