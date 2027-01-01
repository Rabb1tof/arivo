//! An owner's address book is independent of DNS and active proxy routes.
//! Changes are incremental to avoid losing edits made in another browser tab.
use crate::{
    store::{self, Store},
    util::{field, hostname},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const MAX_DOMAINS: usize = 128;
const MAX_NAMES: usize = 2048;

#[derive(Default, Serialize, Deserialize)]
struct Catalog {
    names: BTreeSet<String>,
    // The first zone is the default for new names.
    zones: Vec<String>,
}

impl Catalog {
    fn apply(&mut self, action: &str, values: Vec<String>, zones: bool) -> Result<()> {
        ensure!(
            !values.is_empty() && values.len() <= MAX_DOMAINS,
            crate::language::Msg("server.apps.names")
        );
        let mut names = Vec::new();
        for input in values {
            let trimmed = input.trim();
            let name = trimmed
                .strip_suffix('.')
                .unwrap_or(trimmed)
                .to_ascii_lowercase();
            hostname(&name)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        match action {
            "add" => {
                for name in names {
                    if zones && !self.zones.contains(&name) {
                        self.zones.push(name.clone());
                    }
                    self.names.insert(name);
                }
            }
            "forget" => {
                for name in names {
                    ensure!(
                        !self.zones.contains(&name),
                        crate::language::Msg("server.apps.zone_name")
                    );
                    self.names.remove(&name);
                }
            }
            "unzone" => self.zones.retain(|name| !names.contains(name)),
            "default" => {
                ensure!(
                    names.len() == 1 && self.zones.contains(&names[0]),
                    crate::language::Msg("server.apps.zone")
                );
                self.zones.retain(|name| name != &names[0]);
                self.zones.insert(0, names.remove(0));
            }
            _ => bail!(crate::language::Msg("server.apps.domain_action")),
        }
        ensure!(
            self.names.len() <= MAX_NAMES,
            crate::language::Msg("server.apps.domains")
        );
        ensure!(
            self.zones.len() <= MAX_DOMAINS,
            crate::language::Msg("server.apps.zones")
        );
        Ok(())
    }
}

pub async fn call(db: &Store, node: &str, data: Value) -> Result<Value> {
    let key = format!("domain-catalog:{node}");
    let action = field(&data, "action").to_owned();
    let write = !action.is_empty();
    let result = db
        .run(move |c| {
            let tx = c.transaction()?;
            let mut book = if let Some(current) = store::get::<Catalog>(&tx, &key)? {
                current
            } else {
                let legacy = store::get::<Value>(&tx, "settings")?.unwrap_or(Value::Null);
                let mut initial = Catalog::default();
                let zone = field(&legacy, "zone").trim().to_ascii_lowercase();
                if hostname(&zone).is_ok() {
                    initial.apply("add", vec![zone], true)?;
                }
                initial
            };
            if write {
                let values: Vec<String> = serde_json::from_value(data["names"].clone())
                    .map_err(|e| crate::language::Msg("server.apps.domain_list").because(e))?;
                book.apply(&action, values, data["zones"] == true)?;
                store::put(&tx, &key, &book)?;
            }
            tx.commit()?;
            Ok(json!(book))
        })
        .await?;
    if write {
        db.record_text(
            "domain",
            None,
            crate::language::Msg("server.catalog.domains"),
        )
        .await?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn catalog_imports_legacy_zone_and_keeps_a_hundred_free_names_after_restart() -> Result<()>
    {
        let d = tempfile::tempdir()?;
        let path = d.path().join("db");
        let db = Store::open(&path)?;
        db.save("settings", &json!({"zone":"Old.Test"})).await?;
        assert_eq!(
            call(&db, "local", json!({})).await?["zones"],
            json!(["old.test"])
        );
        let names = (0..100)
            .map(|i| format!("SITE-{i}.Test"))
            .collect::<Vec<_>>();
        let add = json!({"action":"add","names":names,"zones":true});
        let first = call(&db, "local", add.clone()).await?;
        assert_eq!(call(&db, "local", add).await?, first);
        assert_eq!(first["names"].as_array().unwrap().len(), 101);
        assert_eq!(first["zones"][1], "site-0.test");
        assert_eq!(
            call(&db, "edge", json!({})).await?["names"],
            json!(["old.test"])
        );
        let moved = call(
            &db,
            "local",
            json!({"action":"default","names":["site-50.test"]}),
        )
        .await?;
        assert_eq!(moved["zones"][0], "site-50.test");
        drop(db);
        let db = Store::open(&path)?;
        assert_eq!(call(&db, "local", json!({})).await?, moved);
        assert!(
            call(
                &db,
                "local",
                json!({"action":"forget","names":["old.test"]})
            )
            .await
            .is_err()
        );
        let next = call(
            &db,
            "local",
            json!({"action":"unzone","names":["old.test"]}),
        )
        .await?;
        assert_eq!(next["names"].as_array().unwrap().len(), 101);
        let last = call(
            &db,
            "local",
            json!({"action":"forget","names":["old.test"]}),
        )
        .await?;
        assert_eq!(last["names"].as_array().unwrap().len(), 100);
        Ok(())
    }
    #[tokio::test]
    async fn catalog_rejects_malformed_and_oversized_batches_atomically() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("db"))?;
        for bad in [
            "localhost",
            "https://bad.test",
            "*.test",
            "127.0.0.1",
            "bad:80.test",
            "foo\nhost.test",
            "a..test",
        ] {
            assert!(
                call(
                    &db,
                    "local",
                    json!({"action":"add","names":["valid.test",bad]})
                )
                .await
                .is_err()
            );
        }
        assert!(
            call(
                &db,
                "local",
                json!({"action":"add","names":vec!["one.test";129]})
            )
            .await
            .is_err()
        );
        assert_eq!(call(&db, "local", json!({})).await?["names"], json!([]));
        assert!(
            call(
                &db,
                "local",
                json!({"action":"default","names":["unknown.test"]})
            )
            .await
            .is_err()
        );
        Ok(())
    }
}
