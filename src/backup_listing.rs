//! Page the two lists independently. The controller forwards only the
//! effective backup read scope, never credentials or unrelated grants.
use super::*;
use crate::permission::{Mode, Op, Policy};

const SUMMARY_PAGE: usize = 512;
const ITEM_BYTES: usize = crate::broker::MAX_PACKET / 2;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    all: bool,
    projects: BTreeSet<String>,
    instances: BTreeSet<String>,
    denied: BTreeSet<String>,
}

impl Scope {
    fn allows(&self, id: &str) -> bool {
        !self.denied.contains(id)
            && (self.all
                || self.instances.contains(id)
                || id
                    .split_once(':')
                    .is_some_and(|(project, _)| self.projects.contains(project)))
    }

    fn from_readers(node: &str, op: &Op, readers: &[&Policy]) -> Self {
        let mut scope = Self::default();
        for policy in readers {
            if policy.mode_for(op, node, "") == Mode::Allow {
                for target in policy.targets.iter().filter(|t| t.node == node) {
                    if target.project.is_empty() {
                        scope.all = true;
                    } else if target.instance.is_empty() {
                        scope.projects.insert(target.project.clone());
                    } else {
                        scope
                            .instances
                            .insert(format!("{}:{}", target.project, target.instance));
                    }
                }
            }
            // An exception applies only to its own complete grant. Never mix
            // another reader's targets with an allow rule from this one.
            for rule in &policy.rules {
                let id = &rule.resource;
                if !id.is_empty() && rule.node == node && rule.operation == op.id() {
                    if readers
                        .iter()
                        .any(|p| p.permits(node, id) && p.mode_for(op, node, id) == Mode::Allow)
                    {
                        scope.instances.insert(id.clone());
                    } else {
                        scope.denied.insert(id.clone());
                    }
                }
            }
        }
        scope
    }
}

#[derive(Default)]
struct Summary {
    count: usize,
    latest: i64,
    checked: i64,
    protected: bool,
    history_uncertain: bool,
    histories: BTreeMap<String, Retention>,
}

pub(crate) struct Query {
    id: Option<String>,
    snapshot: Option<String>,
    scope: Option<Scope>,
    offset: usize,
    limit: usize,
    instances_offset: usize,
}

impl Query {
    pub(super) fn parse(data: &Value) -> Result<Self> {
        let id = data.get("id").map(|_| text(data, "id")).transpose()?;
        if let Some(id) = id {
            valid_id(id)?;
        }
        let snapshot = data
            .get("snapshot")
            .map(|_| text(data, "snapshot"))
            .transpose()?;
        if let Some(hash) = snapshot {
            ensure!(
                id.is_some() && valid_hash(hash),
                "Укажите инстанс и полный номер копии"
            );
        }
        let number = |name: &str, default| {
            data.get(name)
                .map_or(Some(default), |v| {
                    v.as_u64().and_then(|n| usize::try_from(n).ok())
                })
                .context("Проверьте параметры страницы копий")
        };
        let limit = number("limit", 50)?;
        ensure!((1..=100).contains(&limit), "На странице от 1 до 100 копий");
        Ok(Self {
            id: id.map(str::to_owned),
            snapshot: snapshot.map(str::to_owned),
            scope: data
                .get("_backup_scope")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?,
            offset: number("offset", 0)?,
            limit,
            instances_offset: number("instances_offset", 0)?,
        })
    }

    pub(crate) fn restrict<'a>(
        data: &mut Value,
        node: &str,
        op: &Op,
        readers: impl Iterator<Item = &'a Policy>,
    ) -> Result<Self> {
        let scope = Scope::from_readers(node, op, &readers.collect::<Vec<_>>());
        data["_backup_scope"] = serde_json::to_value(scope)?;
        Self::parse(data)
    }

    fn visible(&self, id: &str) -> bool {
        valid_id(id).is_ok() && self.scope.as_ref().is_none_or(|s| s.allows(id))
    }

    pub(crate) fn allowed(&self) -> bool {
        self.id.as_deref().is_none_or(|id| self.visible(id))
    }

    pub(super) fn page(&self, result: &mut Value, rows: &[Snapshot], keep: usize) -> Result<()> {
        self.page_from(result, rows, keep, None)
    }

    pub(super) fn page_from(
        &self,
        result: &mut Value,
        rows: &[Snapshot],
        keep: usize,
        repo: Option<&store::Repository>,
    ) -> Result<()> {
        ensure!(self.allowed(), "Нет доступа к выбранному инстансу");
        if let Some(trials) = result["trials"].as_array_mut() {
            trials.retain(|t| self.visible(field(t, "id")));
        }
        let mut groups = BTreeMap::<String, Summary>::new();
        let mut total = 0usize;
        let mut items = Vec::new();
        let mut bytes = 0usize;
        let mut add = |row: &Snapshot| -> Result<()> {
            if !self.visible(&row.id) {
                return Ok(());
            }
            let group = groups.entry(row.id.clone()).or_default();
            group.count += 1;
            group.latest = group.latest.max(row.created);
            let protected = group
                .histories
                .entry(row.lineage.clone())
                .or_default()
                .protected(row, keep);
            group.protected |= protected;
            group.history_uncertain |= row.history_uncertain();
            if row.verified() {
                group.checked = group.checked.max(row.checked);
            }
            if self.id.as_ref().is_some_and(|wanted| wanted != &row.id)
                || self
                    .snapshot
                    .as_ref()
                    .is_some_and(|hash| hash != &row.snapshot)
            {
                return Ok(());
            }
            total += 1;
            if total <= self.offset || items.len() == self.limit || bytes >= ITEM_BYTES {
                return Ok(());
            }
            let mut item = row.public();
            item["protected"] = json!(protected);
            bytes += serde_json::to_vec(&item)?.len() + 1;
            if bytes <= ITEM_BYTES {
                items.push(item)
            }
            Ok(())
        };
        if let Some(repo) = repo {
            repo.scan(|row| add(&row))?;
        } else {
            rows.iter().try_for_each(add)?;
        }
        let count = groups.len();
        let summaries:Vec<_> = groups.into_iter().skip(self.instances_offset).take(SUMMARY_PAGE)
            .map(|(id,g)|{
                let mut summary=json!({"id":id,"count":g.count,"latest":g.latest,"checked":g.checked,"protected":g.protected});
                if g.history_uncertain {
                    summary["history_uncertain"] = json!(true);
                }
                if g.histories.len()==1 && let Some(key)=g.histories.keys().next().filter(|k|!k.is_empty()){
                    summary["lineage"]=json!(key);
                }
                summary
            })
            .collect();
        let next = self.offset.saturating_add(items.len());
        let next_group = self.instances_offset.saturating_add(summaries.len());
        result["total"] = json!(total);
        result["offset"] = json!(self.offset);
        result["next_offset"] = json!((next < total).then_some(next));
        result["next_instances_offset"] = json!((next_group < count).then_some(next_group));
        result["items"] = Value::Array(items);
        result["instances"] = Value::Array(summaries);
        result["scoped"] = json!(self.scope.is_some());
        Ok(())
    }

    // Agents before 0.17 return at most 400 unsorted-by-permission rows.
    // Always filter again on the controller, including trial receipts.
    pub(crate) fn check_response(
        &self,
        value: &mut Value,
        authorized: impl Fn(&str) -> bool,
    ) -> Result<()> {
        ensure!(value.is_object(), "Сервер не вернул список копий");
        // Storage-wide diagnostics and owner-only restore options must not
        // be forwarded even by a mixed-version or incorrectly scoped agent.
        if let Some(fields) = value.as_object_mut() {
            fields.remove("unreadable_snapshot");
            fields.remove("partial_index");
        }
        if let Some(rows) = value["items"].as_array_mut() {
            for row in rows.iter_mut().filter_map(Value::as_object_mut) {
                row.remove("keep_allowed");
            }
        }
        let mut legacy = value["scoped"] != true || !value["instances"].is_array();
        for key in ["items", "trials", "instances"] {
            if let Some(list) = value[key].as_array_mut() {
                let count = list.len();
                list.retain(|row| {
                    let id = field(row, "id");
                    self.visible(id) && authorized(id)
                });
                legacy |= count != list.len();
            }
        }
        if legacy {
            // Derive totals only from the rows actually visible. Old responses
            // lack the private fingerprint by design.
            let mut rows = Vec::new();
            for mut row in value["items"]
                .take()
                .as_array_mut()
                .into_iter()
                .flatten()
                .map(Value::take)
            {
                row["fingerprint"] = json!("");
                if let Some(obj) = row.as_object_mut() {
                    obj.remove("protected");
                    obj.remove("recheck");
                    obj.remove("warning");
                }
                rows.push(serde_json::from_value(row)?);
            }
            let keep = value["settings"]["keep"].as_u64().unwrap_or(90);
            self.page(value, &rows, keep as usize)?;
            value["incomplete"] = json!(value["executor"] == true);
        } else if let Some(id) = &self.id
            && let Some(items) = value["items"].as_array_mut()
        {
            items.retain(|row| {
                row["id"] == *id
                    && self
                        .snapshot
                        .as_ref()
                        .is_none_or(|hash| row["snapshot"] == *hash)
            });
        }
        value.as_object_mut().unwrap().remove("scoped");
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/cases/backup_listing.rs"]
mod tests;
