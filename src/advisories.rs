//! Defensive update evidence. Use the vendor's branch and package versions.
//! Imported CI results stay separate from a distribution's signed packages.
use crate::{
    broker::Task,
    dependencies,
    language::{Msg, Text},
    node::Node,
    now,
    util::{digest, field, text},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const CACHE: &str = "support:observations";
const WAIVERS: &str = "support:waivers";

fn distro(s: &str, key: &str) -> String {
    s.lines()
        .filter_map(|s| s.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.trim_matches(['"', '\'']).chars().take(120).collect())
        .unwrap_or_default()
}
fn end_date(os: &str, csv: &str) -> String {
    let own = distro(os, "SUPPORT_END");
    if !own.is_empty() {
        return own;
    }
    let code = distro(os, "VERSION_CODENAME");
    let mut lines = csv.lines();
    let mut names = lines.next().unwrap_or_default().split(',');
    let index = names.position(|v| v == "series").unwrap_or(2);
    let dates = csv
        .lines()
        .next()
        .unwrap_or_default()
        .split(',')
        .position(|k| k == "eol")
        .unwrap_or(5);
    for line in lines {
        let col = line.split(',').collect::<Vec<_>>();
        if col.get(index).copied() == Some(code.as_str()) {
            return col.get(dates).copied().unwrap_or_default().into();
        }
    }
    String::new()
}
fn support(os: &str, csv: &str, today: &str) -> Value {
    let date = end_date(os, csv);
    let valid = date.parse::<jiff::civil::Date>().is_ok();
    let state = if !valid {
        "unknown"
    } else if date.as_str() <= today {
        "ended"
    } else {
        "supported"
    };
    json!({"status":state,"name":distro(os,"PRETTY_NAME"),"version":distro(os,"VERSION_ID"),
        "code":"OS","fixed":"","confidence":if valid{"vendor"}else{"unknown"},
        "source":if distro(os,"SUPPORT_END").is_empty(){"distro-info"}else{"os-release"},"until":if valid{date.as_str()}else{""},"instances":[]})
}
fn release_notes(vendor: &str, series: &str, raw: &[u8]) -> Result<Vec<Value>> {
    let mut list = Vec::new();
    let mut add = |code: &str, name: &str, version: &str, source: bool| {
        if list.len() < 300
            && dependencies::tag(code)
            && dependencies::name_ok(name)
            && dependencies::tag(version)
        {
            list.push(
                json!({"code":code,"name":name,"fixed":version,"source":source,"vendor":vendor}),
            );
        }
    };
    if vendor == "Ubuntu" {
        let data: Value = serde_json::from_slice(raw)?;
        for notice in data["notices"]
            .as_array()
            .ok_or(crate::language::Msg("server.apps.usn"))?
        {
            let code = field(notice, "id");
            if !code.starts_with("USN-") || notice["is_hidden"] == true {
                continue;
            }
            let Some(packages) = notice["release_packages"][series].as_array() else {
                continue;
            };
            // A single Linux advisory can contain hundreds of binary
            // packages. Prefer the fixed source version and compare it to
            // dpkg's source package field. Use binaries for binary-only USNs.
            let by_source = packages.iter().any(|p| {
                p["is_source"] == true
                    && dependencies::name_ok(field(p, "name"))
                    && dependencies::tag(field(p, "version"))
            });
            for p in packages {
                if (p["is_source"] == true) == by_source {
                    add(code, field(p, "name"), field(p, "version"), by_source);
                }
            }
        }
    } else if vendor == "Debian" {
        let mut code = "";
        let mut count = 0;
        for line in std::str::from_utf8(raw)?.lines() {
            if line.starts_with('[') {
                count += 1;
                if count > 150 {
                    break;
                }
                code = line
                    .split_once("] ")
                    .and_then(|(_, v)| v.split_ascii_whitespace().next())
                    .filter(|v| v.starts_with("DSA-"))
                    .unwrap_or_default();
            } else if let Some((branch, data)) = line
                .trim_start()
                .strip_prefix('[')
                .and_then(|v| v.split_once("] - "))
                && branch == series
            {
                let mut parts = data.split_ascii_whitespace();
                if let (Some(name), Some(version)) = (parts.next(), parts.next()) {
                    add(code, name, version, true)
                }
            }
        }
    }
    Ok(list)
}
fn url(vendor: &str, series: &str) -> Result<String> {
    ensure!(
        !series.is_empty()
            && series.len() < 48
            && series
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
        crate::language::Msg("server.apps.os_release")
    );
    Ok(match vendor{
        "Ubuntu"=>format!("https://ubuntu.com/security/notices.json?release={series}&limit=20"),
        "Debian"=>"https://salsa.debian.org/security-tracker-team/security-tracker/-/raw/master/data/DSA/list".into(),
        _=>bail!(crate::language::Msg("server.apps.bulletins")),
    })
}
async fn fetch(vendor: &str, series: &str) -> Result<Vec<Value>> {
    let endpoint = url(vendor, series)?;
    let client = reqwest::Client::builder()
        .user_agent("Arivo software maintenance")
        .connect_timeout(std::time::Duration::from_secs(7))
        .timeout(std::time::Duration::from_secs(18))
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let transfer = || async {
        let mut res = client.get(&endpoint).send().await?.error_for_status()?;
        ensure!(
            res.status().is_success(),
            crate::language::Msg("server.apps.provider")
        );
        let mut input = Vec::new();
        while let Some(part) = res.chunk().await? {
            ensure!(
                input.len() + part.len() <= 16 * 1024 * 1024,
                crate::language::Msg("server.apps.advisory_limit")
            );
            input.extend(part);
        }
        release_notes(vendor, series, &input)
    };
    let mut result = transfer().await;
    if result.as_ref().is_err_and(|e| {
        e.downcast_ref::<reqwest::Error>().is_some_and(|e| {
            e.is_connect() || e.is_timeout() || e.status().is_some_and(|s| s.is_server_error())
        })
    }) {
        tokio::time::sleep(std::time::Duration::from_millis(450)).await;
        result = transfer().await;
    }
    result
}
pub async fn host(remote: bool) -> Result<Value> {
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let (vendor, csv) = match distro(&os, "ID").as_str() {
        "ubuntu" => ("Ubuntu", "/usr/share/distro-info/ubuntu.csv"),
        "debian" => ("Debian", "/usr/share/distro-info/debian.csv"),
        _ => ("", ""),
    };
    let today = time::OffsetDateTime::from_unix_timestamp(now())?
        .date()
        .to_string();
    let mut warnings: Vec<Msg> = Vec::new();
    let mut codes = vec![];
    let mut list = vec![support(
        &os,
        &std::fs::read_to_string(csv).unwrap_or_default(),
        &today,
    )];
    let series = distro(&os, "VERSION_CODENAME");
    let mut vendor_state = "local";
    let mut vendor_error: Option<Text> = None;
    let records = if remote && !vendor.is_empty() {
        match fetch(vendor, &series).await {
            Ok(data) => {
                vendor_state = "checked";
                data
            }
            Err(error) => {
                vendor_state = "unavailable";
                let reason: Text = match error.downcast_ref::<reqwest::Error>() {
                    Some(e) if e.status().is_some() => {
                        Text::literal(format!("HTTP {}", e.status().unwrap().as_u16()))
                    }
                    Some(e) if e.is_timeout() => Msg("server.evidence.timeout").into(),
                    Some(_) => Msg("server.evidence.connect").into(),
                    None => Msg("server.evidence.empty").into(),
                };
                vendor_error = Some(Text {
                    key: "server.evidence.unavailable",
                    args: json!({"vendor":vendor,"reason":reason}),
                });
                Vec::new()
            }
        }
    } else {
        if remote {
            vendor_state = "unsupported";
        }
        Vec::new()
    };
    match crate::packages::advisories(&records).await {
        Ok(report) => {
            if crate::packages::needs_repair(&report) {
                warnings.push(Msg("server.evidence.dpkg"));
            }
            let mut covered = BTreeSet::new();
            for entry in report["notices"].as_array().into_iter().flatten() {
                let mut row = entry.clone();
                row["confidence"] = json!(if row["status"] == "review" {
                    "review"
                } else {
                    "vendor"
                });
                row["instances"] = json!([]);
                if row["status"] == "vendor" {
                    covered.insert(field(&row, "name").to_owned());
                }
                list.push(row);
            }
            for p in report["updates"].as_array().into_iter().flatten() {
                if list.len() >= 1600 {
                    warnings.push(Msg("server.evidence.partial"));
                    break;
                }
                let name = field(p, "name");
                if covered.contains(name) {
                    continue;
                }
                let ids = p["notices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|s| dependencies::tag(s))
                    .collect::<Vec<_>>();
                let status = if p["trusted"] != true {
                    "unknown"
                } else if p["security"] == true {
                    "vendor"
                } else {
                    "available"
                };
                if ids.is_empty() {
                    let key = if status == "vendor" {
                        "server.evidence.security"
                    } else {
                        "server.evidence.package"
                    };
                    codes.push((list.len(), key));
                }
                list.push(json!({"name":name,"version":p["current"],"fixed":p["version"],"held":p["held"],
                    "status":status,"source":p["source"],"confidence":if status=="vendor"{"vendor"}else{"package"},
                    "code":if ids.is_empty(){if status=="vendor"{"Security update".into()}else{"Package".into()}}else{ids.join(", ")},"instances":[]}));
            }
        }
        Err(_) => warnings.push(Msg("server.evidence.manager")),
    }
    // Bound the same primary rows as before. Optional captions do not
    // remove a package from the report or change the waiver identifier.
    let original = list.len();
    while serde_json::to_vec(&list)?.len() > 720 * 1024 {
        list.truncate(list.len() * 3 / 4);
    }
    if list.len() < original {
        warnings.push(Msg("server.evidence.report_limit"));
    }
    for (index, key) in codes {
        if let Some(row) = list.get_mut(index) {
            row["labels"]["code"] = json!(Msg(key).presentation());
        }
    }
    let warnings = warnings
        .into_iter()
        .map(Msg::presentation)
        .collect::<Vec<_>>();
    Ok(
        json!({"items":list,"warnings":warnings.iter().map(Text::english).collect::<Vec<_>>(),
        "warning_labels":warnings,"notices":records.len(),"vendor":vendor,"series":series,"remote":remote,
        "vendor_state":vendor_state,"vendor_error":vendor_error.as_ref().map(Text::english).unwrap_or_default(),
        "labels":{"vendor_error":vendor_error}}),
    )
}

fn append_report(
    groups: &mut BTreeMap<String, Value>,
    id: &str,
    artifact: &str,
    label: &str,
    report: &dependencies::Report,
) {
    let identity = if artifact.is_empty() { id } else { artifact };
    let mut add = |code: &str,
                   name: &str,
                   version: &str,
                   fixed: &str,
                   severity: &str,
                   status: &str,
                   source: Msg| {
        let key = digest(json!([identity, code, name, version]).to_string());
        if groups.len() >= 2000 && !groups.contains_key(&key) {
            return;
        }
        let entry=groups.entry(key.clone()).or_insert_with(||{
            let mut row=json!({"key":key,"code":code,"name":name,"version":version,"fixed":fixed,"status":status,
                "severity":severity,"source":source.english(),"labels":{"source":source.presentation()},
                "confidence":"report","artifact":artifact,"instances":[]});
            if artifact.is_empty() && report.findings.is_empty() {
                row["labels"]["name"]=json!(Msg("server.evidence.no_build").presentation());
            }
            row
        });
        if entry["fixed"] != fixed || entry["status"] != status {
            entry["status"] = json!("review");
            entry["confidence"] = json!("conflict");
        }
        let ids = entry["instances"].as_array_mut().unwrap();
        if !ids.iter().any(|v| *v == id) {
            ids.push(json!(id));
        }
    };
    if report.findings.is_empty() {
        add(
            "SBOM",
            label,
            "",
            "",
            "unknown",
            "unknown",
            if report.components.is_empty() {
                Msg("server.evidence.missing")
            } else {
                Msg("server.evidence.unassessed")
            },
        );
    }
    for f in &report.findings {
        add(
            &f.code,
            &f.name,
            &f.version,
            &f.fixed,
            &f.severity,
            &f.state,
            Msg("server.evidence.source"),
        );
    }
}
async fn refresh(node: &Node, remote: bool) -> Result<Value> {
    let _hold = node
        .checks
        .try_acquire()
        .map_err(|e| crate::language::Msg("server.deploy.checking").because(e))?;
    let mut observed = if node.broker.enabled() {
        node.broker.run(Task::Advisories { remote }).await?
    } else {
        host(false).await?
    };
    let mut groups = BTreeMap::new();
    let mut missing = Vec::new();
    let mut stopped = Vec::new();
    for app in node.deployments().await? {
        let id = app.config.id();
        observed["releases"][&id] = json!(app.runtime.release);
        if !app.runtime.running {
            stopped.push(id.clone());
        }
        match dependencies::inventory(node, &app).await {
            Ok(items) => {
                for (artifact, label, r, _) in items {
                    append_report(&mut groups, &app.config.id(), &artifact, &label, &r);
                }
            }
            Err(_) => missing.push(id),
        }
    }
    let entries = observed["items"]
        .as_array_mut()
        .ok_or(crate::language::Msg("server.apps.report"))?;
    for row in entries.iter_mut() {
        row["key"] = json!(digest(
            json!([
                row["name"],
                row["version"],
                row["code"],
                row["fixed"],
                row["status"],
                row["source"]
            ])
            .to_string()
        ));
    }
    entries.extend(groups.into_values());
    let count = entries.len();
    let urgent = entries
        .iter()
        .filter(|v| matches!(field(v, "status"), "ended" | "vendor"))
        .count();
    observed["unavailable"] = json!(missing);
    observed["stopped"] = json!(stopped);
    if count >= 2000 {
        let warning = Msg("server.evidence.truncated");
        let index = observed["warnings"]
            .as_array()
            .ok_or(Msg("server.apps.report"))?
            .len();
        if !observed["warning_labels"].is_array() {
            observed["warning_labels"] = json!([]);
        }
        let labels = observed["warning_labels"].as_array_mut().unwrap();
        labels.resize(index, Value::Null);
        labels.push(json!(warning.presentation()));
        observed["warnings"]
            .as_array_mut()
            .unwrap()
            .push(json!(warning.english()));
    }
    observed["checked"] = json!(now());
    node.db.save(CACHE, &observed).await?;
    let audit = crate::store::Store::announcement_writer(
        crate::store::UpdatePage::Security,
        Some(("local", "advisory", "done")),
        &Text {
            key: "server.evidence.summary",
            args: json!({"count":count,"urgent":urgent}),
        },
    );
    node.db.run(move |db| audit(db)).await?;
    Ok(
        json!({"checked":observed["checked"],"count":count,"urgent":urgent,"vendor_state":observed["vendor_state"],"missing":missing.len(),"stopped":stopped.len()}),
    )
}

pub async fn call(node: &Node, action: &str, data: &Value) -> Result<Value> {
    if action == "advisory-check" {
        return refresh(node, data["vendor"] == true).await;
    }
    let mut snapshot = node
        .db
        .load::<Value>(CACHE)
        .await?
        .unwrap_or_else(|| json!({"items":[],"warnings":[]}));
    let mut waivers = node
        .db
        .load::<BTreeMap<String, Value>>(WAIVERS)
        .await?
        .unwrap_or_default();
    waivers.retain(|_, v| v["until"].as_i64().is_some_and(|t| t > now()));
    if action == "advisory-defer" {
        let key = text(data, "key")?;
        ensure!(
            snapshot["items"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["key"] == key)),
            crate::language::Msg("server.apps.warning_changed")
        );
        if data["resume"] == true {
            waivers.remove(key);
        } else {
            let until = data["until"].as_i64().unwrap_or_default();
            let reason = text(data, "reason")?.trim();
            ensure!(
                until > now()
                    && until <= now() + 90 * 86400
                    && !reason.is_empty()
                    && reason.len() <= 500
                    && !reason.chars().any(|c| c.is_control()),
                crate::language::Msg("server.apps.defer")
            );
            ensure!(
                waivers.len() < 512 || waivers.contains_key(key),
                crate::language::Msg("server.apps.too_many")
            );
            waivers.insert(key.to_owned(), json!({"until":until,"reason":reason}));
        }
        node.db.save(WAIVERS, &waivers).await?;
        let audit = crate::store::Store::announcement_writer(
            crate::store::UpdatePage::Security,
            None,
            &Msg("server.evidence.waiver").presentation(),
        );
        node.db.run(move |db| audit(db)).await?;
        return Ok(json!({"ok":true}));
    }
    ensure!(
        action == "advisories",
        crate::language::Msg("server.grant.select")
    );
    let category = field(data, "status");
    let q = field(data, "query").to_lowercase();
    ensure!(q.len() <= 150, crate::language::Msg("server.apps.query"));
    let offset = data["offset"].as_u64().unwrap_or_default() as usize;
    let apps = node.deployments().await?;
    let active = apps
        .iter()
        .map(|d| (d.config.id(), d.runtime.release.clone()))
        .collect::<BTreeMap<_, _>>();
    let missing = snapshot["unavailable"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>();
    let coverage=apps.iter().filter_map(|app|{
        let id=app.config.id();
        let same=snapshot["releases"][&id]==app.runtime.release;
        if !same||(!missing.contains(id.as_str())&&app.runtime.running){return None}
        Some(json!({"id":id,"stopped":!app.runtime.running,"unavailable":missing.contains(id.as_str())}))
    }).take(100).collect::<Vec<_>>();
    snapshot.as_object_mut().unwrap().remove("unavailable");
    snapshot.as_object_mut().unwrap().remove("stopped");
    snapshot["instance_checks"] = json!(coverage);
    let mut rows = snapshot["items"]
        .take()
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut totals = BTreeMap::<String, usize>::new();
    rows.retain_mut(|r| {
        let key = field(r, "key").to_owned();
        if let Some(changes) = r["instances"].as_array_mut()
            && !changes.is_empty()
        {
            changes.retain(|v| {
                v.as_str().is_some_and(|id| {
                    active.contains_key(id) && snapshot["releases"][id] == active[id]
                })
            });
            if changes.is_empty() {
                return false;
            }
        }
        if let Some(waiver) = waivers.get(&key) {
            r["deferred"] = waiver.clone();
        }
        let label = if !r["deferred"].is_null() {
            "deferred"
        } else {
            field(r, "status")
        };
        *totals.entry(label.into()).or_default() += 1;
        let show = if category == "attention" {
            matches!(label, "review" | "vendor" | "ended")
        } else {
            category.is_empty() || label == category
        };
        show && (q.is_empty()
            || ["name", "code", "source"].iter().any(|k| {
                field(r, k).to_lowercase().contains(&q)
                    || Text::from_server(&r["labels"][*k]).is_some_and(|v| {
                        v.key.starts_with("server.evidence.")
                            && v.to_string().to_lowercase().contains(&q)
                    })
            }))
    });
    let count = rows.len();
    rows.sort_by_key(|r| match field(r, "status") {
        "ended" => 0,
        "vendor" => 1,
        "review" => 2,
        "unknown" => 3,
        _ => 4,
    });
    snapshot.as_object_mut().unwrap().remove("releases");
    snapshot["items"] = json!(rows.into_iter().skip(offset).take(100).collect::<Vec<_>>());
    snapshot["total"] = json!(count);
    snapshot["totals"] = json!(totals);
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supported_ubuntu_query_is_scoped_and_one_source_cannot_crowd_out_other_notices() -> Result<()>
    {
        let request = url("Ubuntu", "noble")?;
        assert_eq!(
            request,
            "https://ubuntu.com/security/notices.json?release=noble&limit=20"
        );
        assert!(url("Ubuntu", "noble&limit=60").is_err());
        let mut pkgs = vec![json!({"name":"kernel","version":"6.9.0","is_source":true})];
        pkgs.extend(
            (0..780)
                .map(|i| json!({"name":format!("linux-{i}"),"version":"6.9.0","is_source":false})),
        );
        let example = json!({"notices":[{"id":"USN-77-1","release_packages":{"noble":pkgs}},{"id":"USN-83-1","release_packages":{"noble":[{"name":"demo","version":"1.0-2ubuntu0.2","is_source":false}]}}]});
        let notes = release_notes("Ubuntu", "noble", &serde_json::to_vec(&example)?)?;
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0]["source"], true);
        assert_eq!(notes[1]["name"], "demo");
        if let Ok(path) = std::env::var("ARIVO_TEST_USN") {
            let records = release_notes("Ubuntu", "noble", &std::fs::read(path)?)?;
            assert!(!records.is_empty() && records.iter().all(|r| r["vendor"] == "Ubuntu"));
            assert!(serde_json::to_vec(&records)?.len() < 100 * 1024);
        }
        Ok(())
    }
    #[test]
    fn exact_release_and_end_date_are_required() -> Result<()> {
        let example = r#"{"notices":[{"id":"USN-77-1","release_packages":{"noble":[{"name":"demo","version":"1.0-2ubuntu0.2","is_source":false}],"other":[{"name":"wrong","version":"5"}]}}]}"#;
        let notes = release_notes("Ubuntu", "noble", example.as_bytes())?;
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0]["fixed"], "1.0-2ubuntu0.2");
        let dsa=release_notes("Debian","trixie",b"[25 Dec 2026] DSA-881-1 demo - security update\n [trixie] - demo 1:1.0-4+deb13u8\n [bookworm] - demo 0.9\n")?;
        assert_eq!(dsa[0]["name"], "demo");
        let os = "VERSION_CODENAME=noble\nID=ubuntu\nPRETTY_NAME=\"Ubuntu test\"";
        let csv = "version,codename,series,created,release,eol\n24,test,noble,1,1,2029-01-01\n";
        assert_eq!(support(os, csv, "2028-01-01")["status"], "supported");
        assert_eq!(support(os, csv, "2029-12-01")["status"], "ended");
        assert_eq!(support(os, "", "2026-01-01")["status"], "unknown");
        Ok(())
    }
    #[tokio::test]
    async fn historical_missing_build_key_and_user_deferral_survive_translation() {
        let marker = "Нет данных о сборке";
        let key = digest(json!(["app:prod", "SBOM", marker, ""]).to_string());
        let mut groups = BTreeMap::new();
        append_report(
            &mut groups,
            "app:prod",
            "",
            marker,
            &dependencies::Report::default(),
        );
        let row = groups.get(&key).expect("v1 key");
        let mut source = json!({"items":[row],"warnings":["legacy notice"],"checked":1711111111});
        source["items"][0]["deferred"] =
            json!({"until":1711118888,"reason":"review by owner · 🧪"});
        for (tag, caption) in [
            ("en", "No build information"),
            ("de", "Keine Build-Informationen"),
            ("ru", marker),
        ] {
            let mut response = source.clone();
            crate::language::resolve("panel", tag)
                .scope(async { dependencies::present("advisories", &mut response) })
                .await;
            let item = &response["items"][0];
            assert_eq!(item["display"]["name"], caption);
            for field in [
                "key",
                "artifact",
                "name",
                "code",
                "deferred",
                "instances",
                "status",
                "confidence",
            ] {
                assert_eq!(item[field], source["items"][0][field]);
            }
            assert_eq!(
                response["warning_labels"][0]["args"]["text"],
                "legacy notice"
            );
            assert_eq!(source["checked"], response["checked"]);
        }
    }

    #[test]
    fn one_artifact_merges_all_consumers_and_conflicting_reports_need_review() {
        let mut groups = BTreeMap::new();
        let mut report = dependencies::Report::default();
        report.findings.push(dependencies::Finding {
            code: "ADV-1".into(),
            name: "library".into(),
            version: "3".into(),
            fixed: "4".into(),
            state: "resolved".into(),
            ..Default::default()
        });
        append_report(&mut groups, "shop:test", "same-image", "app", &report);
        report.findings[0].state = "review".into();
        append_report(&mut groups, "shop:prod", "same-image", "api", &report);
        assert_eq!(groups.len(), 1);
        let row = groups.values().next().unwrap();
        assert_eq!(row["instances"].as_array().unwrap().len(), 2);
        assert_eq!(row["confidence"], "conflict");
    }
}
