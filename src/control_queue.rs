//! Small durable receipts survive retries and reconnects. Unapproved request
//! bodies (including env variables) exist only in the bounded in-memory queue.
use super::{Actor, Denied, Grant, Mode, Op, Web, authorize, execute, node_call};
use crate::{
    now,
    trace::Trace,
    util::{digest, field, text},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
struct Receipt {
    id: Uuid,
    actor_id: Uuid,
    kind: String,
    actor: String,
    op: String,
    title: String,
    node: String,
    resource: String,
    created: i64,
    expires: i64,
    state: String,
    fingerprint: String,
    boot: Uuid,
    summary: Value,
    resolved_by: Option<String>,
    result: Option<Value>,
}
impl Receipt {
    fn effective(&self, s: &Web) -> &str {
        match self.state.as_str() {
            "pending" if self.expires <= now() || self.boot != s.control.boot.0 => "expired",
            "running" if self.boot != s.control.boot.0 => "unknown",
            state => state,
        }
    }
    fn public(&self, s: &Web) -> Value {
        json!({"operation_id":self.id,"actor":self.actor,"kind":self.kind,"operation":self.op,
            "title":self.title,"node":self.node,"resource":self.resource,"created":self.created,"expires":self.expires,
            "state":self.effective(s),"summary":self.summary,"resolved_by":self.resolved_by,"result":self.result})
    }
    async fn save(&self, s: &Web) -> Result<()> {
        s.node.db.save(&format!("receipt:{}", self.id), self).await
    }
}
pub(super) struct Pending {
    actor: Actor,
    operation: &'static Op,
    data: Value,
    expires: i64,
    snapshot: String,
}

fn summary(data: &Value) -> Value {
    let mut result = json!({});
    for (name, src) in [
        ("", data),
        ("config.", &data["config"]),
        ("settings.", &data["settings"]),
        ("job.", &data["job"]),
    ] {
        for key in [
            "project",
            "source",
            "update_id",
            "snapshot",
            "component",
            "impact",
            "end",
            "release",
            "instance",
            "method",
            "template",
            "branch",
            "version",
            "port",
            "bind",
            "publish",
            "service",
            "id",
            "channel",
            "action",
            "enabled",
            "delete_data",
            "target",
            "domain",
            "kind",
            "endpoint",
            "bucket",
            "namespace",
            "keep",
            "cron",
            "zone",
            "host",
            "mode",
            "engine",
            "minutes",
        ] {
            let value = &src[key];
            if value.is_boolean()
                || value.is_number()
                || value
                    .as_str()
                    .is_some_and(|s| s.len() <= 150 && !s.contains(['?', '@', '\n', '\r']))
            {
                result[format!("{name}{key}")] = value.clone();
            }
        }
        for key in ["ids", "targets", "domains", "ports"] {
            if let Some(items) = src[key].as_array() {
                let public=items.iter().take(32).filter_map(|v|{
                    if let Some(t)=v.as_str(){
                        return (t.len()<=255&&!t.contains(['\n','?','@'])).then(||json!(t))
                    }
                    if key=="ports" {return Some(json!({"host":v["host"].as_u64(),"target":v["target"].as_u64(),"public":v["public"].as_bool(),"protocol":field(v,"protocol").chars().take(4).collect::<String>()}))}
                    None
                }).collect::<Vec<_>>();
                result[format!("{name}{key}")] = json!(public);
            }
        }
    }
    if let Some(vars) = data["config"]["env"].as_object() {
        result["variables"] = json!(vars.len())
    }
    if data["config"].get("compose_yaml").is_some() {
        result["compose"] = json!(format!(
            "Загруженный файл · {}",
            &digest(field(&data["config"], "compose_yaml"))[..12]
        ))
    }
    if let Some(cfg) = data.get("config") {
        if !field(cfg, "repo").is_empty()
            && let Ok(url) = url::Url::parse(field(cfg, "repo"))
        {
            result["git"] = json!(format!(
                "{}{}",
                url.host_str().unwrap_or_default(),
                url.path()
            ));
        }
        for key in ["start", "build"] {
            if !field(cfg, key).is_empty() {
                result[key] = json!("Задана пользовательская команда");
            }
        }
    }
    result
}

async fn snapshot(
    s: &Web,
    node: &str,
    op: &Op,
    data: &Value,
    resource: &str,
) -> Result<(String, String)> {
    let mut state = json!({"version":env!("CARGO_PKG_VERSION")});
    if !resource.is_empty() {
        let apps = node_call(s, node, "projects", json!({})).await?;
        if let Some(old) = apps
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == resource))
        {
            state["current"] = json!([
                old["runtime"]["release"],
                old["runtime"]["changed"],
                old["domains"],
                old["publish"],
                old["runtime"]["running"]
            ]);
        }
    }
    if op.name == "deploy" && data["config"].is_object() {
        let cfg = &data["config"];
        let reply = node_call(
            s,
            node,
            "preview",
            json!({"config":cfg,"edit":data["edit"]==true,
            "placement":data["edit"]!=true,"merge_env":data["merge_env"]==true,
            "remove_env":data["remove_env"].as_array().cloned().unwrap_or_default()}),
        )
        .await?;
        ensure!(
            reply["choose_service"] != true
                && !reply["missing"].as_array().is_some_and(|v| !v.is_empty()),
            "Уточните сервис или задайте обязательные переменные"
        );
        if cfg["method"] == "compose" {
            ensure!(
                data["preview"].is_string() && data["preview"] == reply["hash"],
                "Получите свежий предпросмотр Compose"
            )
        }
        state["review"] = json!([
            reply["hash"],
            reply["revision"],
            reply["bind"],
            reply["service"]
        ]);
    }
    if op.scope == "panel" {
        let nodes = s.fleet.nodes(&s.node).await?;
        state["servers"] = Value::Array(
            nodes
                .as_array()
                .context("Нет серверов")?
                .iter()
                .map(|r| json!([r["id"], r["control"], r["updates"], r["version"]]))
                .collect(),
        );
    }
    Ok((
        digest(state.to_string()),
        state["review"][1].as_str().unwrap_or_default().into(),
    ))
}

async fn load(s: &Web, id: Uuid) -> Result<Option<Receipt>> {
    s.node.db.load(&format!("receipt:{id}")).await
}
pub(super) async fn status(s: &Web, a: &Actor, id: Uuid) -> Result<Value> {
    let record = load(s, id)
        .await?
        .filter(|r| r.actor_id == a.id && r.kind == a.kind)
        .context("Операция не найдена")?;
    Ok(record.public(s))
}
pub(super) async fn submit(
    s: &Web,
    a: &Actor,
    op: &'static Op,
    node: &str,
    data: Value,
    mode: Mode,
) -> Result<Value> {
    match prepare(s, a, op, node, data, mode).await? {
        Prepared::Saved(value) => Ok(value),
        Prepared::Run(work) => {
            let (receipt, pending) = *work;
            run(s, receipt, pending, None).await
        }
    }
}

enum Prepared {
    Saved(Value),
    Run(Box<(Receipt, Pending)>),
}

pub(in crate::api) async fn cancel_trigger(s: &Web, rule: Uuid, id: Uuid) -> Result<bool> {
    let mut pending = s.control.gate.lock().await;
    let Some(mut item) = load(s, id).await? else {
        return Ok(false);
    };
    if item.kind != "trigger" || item.actor_id != rule || item.state != "pending" {
        return Ok(false);
    }
    item.state = "expired".into();
    item.save(s).await?;
    pending.remove(&id);
    Ok(true)
}

// A trigger can only enqueue a reviewed action. It cannot reach the
// immediate branch or act as an owner. Re-check the live rule on approval.
pub(in crate::api) async fn ask_rule(
    s: &Web,
    request: super::automation::Proposal<'_>,
    data: Value,
) -> Result<()> {
    use crate::permission::{Policy, Target, lookup};
    let op = lookup("node", request.operation).context("Неизвестное действие правила")?;
    ensure!(
        matches!(op.name, "service-restart" | "cleanup-run"),
        "Действие правила не разрешено"
    );
    let actor = Actor {
        id: request.id,
        source: None,
        kind: "trigger",
        name: format!("Правило · {}", request.title),
        generation: request.generation,
        policy: Policy {
            mode: Mode::Ask,
            targets: vec![Target {
                node: request.node.into(),
                ..Default::default()
            }],
            operations: vec![op.id()],
            ..Default::default()
        },
    };
    let saved = prepare(s, &actor, op, request.node, data, Mode::Ask).await?;
    ensure!(
        matches!(saved, Prepared::Saved(_)),
        "Правилу нужно решение владельца"
    );
    Ok(())
}

async fn prepare(
    s: &Web,
    a: &Actor,
    op: &'static Op,
    node: &str,
    mut data: Value,
    mode: Mode,
) -> Result<Prepared> {
    if op.zone == "clients" {
        // Validate even custom approval rules on reads before an untrusted
        // request can be summarized or kept in the volatile approval queue.
        crate::client_access::Request::parse(op.name, &data)?;
    }
    let id = Uuid::parse_str(text(&data, "request_id")?)
        .context("Для изменения передайте уникальный UUID в request_id")?;
    let hash = digest(serde_json::to_vec(&(
        a.id,
        a.generation,
        node,
        op.id(),
        &data,
    ))?);
    let repeat = |r: Receipt| -> Result<Prepared> {
        ensure!(
            r.actor_id == a.id && r.kind == a.kind && r.fingerprint == hash,
            "Номер операции занят другим запросом"
        );
        Ok(Prepared::Saved(r.public(s)))
    };
    if let Some(existing) = load(s, id).await? {
        return repeat(existing);
    }
    let resource = crate::permission::resource(op, &data)?;
    let fresh = a.refresh(s).await?;
    if op.scope == "panel" {
        data.as_object_mut()
            .context("Ожидается объект")?
            .remove("request_id");
    }
    // Node receipts cannot collide with IDs supplied directly by other clients.
    else {
        data["request_id"] = json!(Uuid::new_v4());
    }
    let (stamp, revision) = if mode == Mode::Ask {
        snapshot(s, node, op, &data, &resource).await?
    } else {
        (String::new(), String::new())
    };
    let mut details = if op.name == "migration-start" {
        s.placements.migration_summary(&data)?
    } else {
        summary(&data)
    };
    if op.scope == "panel" && super::automation::handles(op.name) {
        super::automation::decision(s, op.name, &data, &mut details).await?;
    }
    if op.name == "dependency-branch" {
        let query = crate::dependency_edit::review_query(&data)?;
        let review = node_call(s, node, "dependency-branch-plan", query).await?;
        ensure!(
            mode == Mode::Ask
                && review["approval"] == data["approval"]
                && review["artifact"] == data["artifact"]
                && review["base"] == data["base"]
                && review["id"] == data["id"]
                && review["release"] == data["release"],
            "План записи Git изменился. Получите актуальное сравнение"
        );
        // Persist only the node's redacted diff, never a caller's file body.
        details = json!({"git_change":review});
    }
    if op.name == "deploy" && data["config"]["template"] == "adguard-home" {
        let dns: crate::network_templates::Access =
            serde_json::from_value(data["config"]["dns"].clone())
                .context("Выберите привязку DNS")?;
        dns.check()?;
        details["DNS · TCP и UDP 53"] = json!(format!("{} · {}", dns.interface, dns.address));
        details["Разрешённые клиенты"] = json!(dns.clients.join(", "));
    }
    if op.zone == "clients" && op.right != "read" {
        let checked = node_call(s, node, "client-plan", data.clone()).await?;
        crate::client_access::confirm(op.name, &data, &checked)?;
        details = json!({"Сервис":checked["provider"],"Действие":checked["title"],
            "Получатель":checked["recipient"],"Последствия":checked["impact"]});
    }
    if matches!(op.name, "package-install" | "package-upgrade") {
        details["Начало окна"] = json!(data["start"].as_i64());
        details["Пакеты"] = json!(
            data["packages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str())
                .filter(|v| v
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-+:~".contains(&b)))
                .take(256)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if op.name.starts_with("probe-") {
        details["Наблюдатель"] = json!(
            field(&data, "observer")
                .chars()
                .take(80)
                .collect::<String>()
        );
        if let Ok(site) = serde_json::from_value::<crate::observation::Site>(data["site"].clone()) {
            site.validate()?;
            details["Адрес"] = json!(format!(
                "{} · {}:{} · {}",
                site.instance, site.host, site.port, site.kind
            ));
        }
    }
    if matches!(op.name, "linux-account-apply" | "linux-account-delete") {
        let checked = node_call(s, node, "linux-account-plan", data.clone()).await?;
        crate::linux_accounts::confirm(op.name, &data, &checked)?;
        details = json!({"Операция Linux":checked["summary"],"Описание":checked["label"],"Последствия":checked["notice"]});
    }
    if op.name == "ssh-apply" {
        let checked = node_call(s, node, "ssh-plan", data.clone()).await?;
        ensure!(
            data["confirm"] == true
                && data["verified_access"] == true
                && data["prepared"] == checked["prepared"]
                && text(&data, "plan")? == text(&checked, "plan")?,
            "План SSH изменился. Проверьте доступ заново"
        );
        details = json!({"Пользователь Linux":checked["user"],"Действие":if checked["action"]=="grant"{"Выдать временный доступ"}else{"Отозвать временный доступ"},
            "Отпечаток":checked["fingerprint"],"Срок до (UTC)":time::OffsetDateTime::from_unix_timestamp(checked["expires"].as_i64().context("Укажите срок")?)?.to_string(),
            "Резервная учётная запись":checked["recovery"]});
    }
    if op.name == "infrastructure-link" {
        let plan = crate::topology::call(
            &s.node,
            &s.fleet,
            "link-preview",
            &data,
            Some(&fresh.policy),
        )
        .await?;
        details["Потребитель"] = plan["from"].clone();
        details["Зависимость"] = plan["to"].clone();
    }
    if matches!(
        op.name,
        "release-track" | "start-release" | "retry-release" | "system-update"
    ) {
        if let Some(track) = data.get("track") {
            let name: crate::update::Track =
                serde_json::from_value(track.clone()).context("Выберите канал")?;
            details["Канал"] = json!(match name {
                crate::update::Track::Installed => "Канал установщика",
                crate::update::Track::Stable => "Стабильные выпуски",
                crate::update::Track::Prerelease => "Предрелизы",
            });
        }
        if crate::update::preview(field(&data, "version")) || data["accept_prerelease"] == true {
            details["Тип выпуска"] = json!("Предрелиз. Возможны ошибки");
        }
    }
    if op.name == "disk-mount" {
        let target = text(&data, "target")?;
        crate::disks::mount_unit(target)?;
        let checked = node_call(s, node, "disk-mount-plan", json!({"target":target})).await?;
        ensure!(
            data["confirm"] == true && text(&data, "plan")? == text(&checked, "plan")?,
            "План подключения устарел"
        );
        details["Каталог только для чтения"] = json!(target);
        details["UUID раздела"] = checked["uuid"].clone();
    }
    if op.name == "cleanup-run" {
        let mut query = json!({});
        if let Some(only) = data.get("only") {
            query["only"] = only.clone();
        }
        let preview = node_call(s, node, "cleanup-preview", query).await?;
        ensure!(
            data.get("only").is_none() || preview["selectable"] == true,
            "Для выборочной очистки обновите агент"
        );
        ensure!(
            text(&data, "confirmed")? == text(&preview, "confirmed")?,
            "Список изменился. Откройте предпросмотр заново"
        );
        let files = preview["items"]
            .as_array()
            .context("Требуется предпросмотр очистки")?;
        details["Будет удалено объектов"] = json!(files.len());
        details["Оценка в байтах"] = preview["bytes"].clone();
        let names = files
            .iter()
            .take(20)
            .map(|item| field(item, "name"))
            .collect::<Vec<_>>()
            .join(", ");
        details[if files.len() > 20 {
            "Первые 20 объектов"
        } else {
            "Объекты"
        }] = json!(names);
    }
    if op.name == "personal-save" || op.name == "personal-delete" {
        let saving = op.name == "personal-save";
        let checked = if saving {
            node_call(
                s,
                node,
                "personal-preview",
                json!({"id":text(&data,"id")?,"release":data["release"]}),
            )
            .await?
        } else {
            crate::personal::panel(&s.node, &s.fleet, "personal-template", &data).await?
        };
        ensure!(
            data["confirm"] == true && text(&data, "plan")? == text(&checked, "plan")?,
            "Просмотрите личный шаблон заново"
        );
        details["Личный шаблон"] = json!(
            text(if saving { &data } else { &checked }, "name")?
                .chars()
                .take(64)
                .collect::<String>()
        );
        details["Способ запуска"] = checked["recipe"]["config"]["method"].clone();
        details["Переменных без значений"] = json!(
            checked["recipe"]["fields"]
                .as_object()
                .map_or(0, |x| x.len())
        );
    }
    if op.name == "unit-apply" {
        let id = text(&data, "id")?;
        let action = text(&data, "action")?;
        let checked = node_call(
            s,
            node,
            "unit-plan",
            json!({"id":id,"action":action,"limits":data["limits"]}),
        )
        .await?;
        ensure!(
            data["confirm"] == true && text(&data, "plan")? == text(&checked, "plan")?,
            "План изменения службы устарел"
        );
        details.as_object_mut().unwrap().remove("id");
        details.as_object_mut().unwrap().remove("action");
        details["Служба"] = json!(text(&checked, "id")?);
        details["Изменение"] = json!(match action {
            "enable" => "Включить автозапуск",
            "disable" => "Отключить автозапуск",
            _ => "Изменить лимиты",
        });
        if action == "limits" {
            for (field, title) in [
                ("memory_high_mib", "Порог памяти, МиБ"),
                ("cpu_percent", "Процессор, %"),
                ("tasks_max", "Лимит задач"),
            ] {
                if let Some(n) = data["limits"][field].as_u64() {
                    details[title] = if n == 0 {
                        json!("Снять ограничение")
                    } else {
                        json!(n)
                    };
                }
            }
        }
    }
    if op.name == "app-update-start" {
        let targets = data["targets"]
            .as_array()
            .context("Укажите порядок обновления")?
            .iter()
            .take(16)
            .map(|p| {
                format!(
                    "{} · {}",
                    field(p, "node").chars().take(64).collect::<String>(),
                    field(p, "id").chars().take(85).collect::<String>()
                )
            })
            .collect::<Vec<_>>();
        details["Порядок обновления"] = json!(targets.join(" → "));
        details["Начало окна"] = json!(data["start"].as_i64());
    }
    if op.name == "dependency-apply" {
        let checked=node_call(s,node,"dependency-plan",json!({
            "id":text(&data,"id")?,"release":text(&data,"release")?,"reference":data["reference"],
            "expires":data["expires"]
        })).await?;
        ensure!(
            data["confirm"] == true
                && checked["changed"] == true
                && data["reference"] == checked["reference"]
                && data["expires"] == checked["expires"]
                && text(&data, "plan")? == text(&checked, "plan")?,
            "План обновления приложения устарел"
        );
        details["Проверенная версия"] = checked["reference"].clone();
        details["План действует до"] = checked["expires"].clone();
        for row in checked["artifacts"].as_array().into_iter().flatten() {
            details[format!("Сборка · {}", field(row, "label"))] = json!(format!(
                "{} → {}",
                field(row, "current"),
                field(row, "target")
            ));
        }
        details["Изменений в отчётах"] = checked["diff"]["count"].clone();
    }
    if op.name == "template-apply" {
        details["Переход на основную версию"] = json!(data["approval"]["major"] == true);
        details["План действует до"] = data["approval"]["expires"].clone();
        details["Старая установка"] = json!(data["approval"]["reviewed_legacy"] == true);
    }
    if op.name == "catalog-apply" {
        let state = node_call(s, node, "catalog-status", json!({})).await?;
        if state["available"]["hash"] == data["hash"] {
            details["Каталог"] = state["available"]["label"].clone();
        }
    }
    if !revision.is_empty() && data["edit"] != true {
        details["revision"] = json!(revision);
        data["placement_revision"] = json!(revision);
    }
    let receipt = Receipt {
        id,
        actor_id: a.id,
        actor: a.name.clone(),
        kind: a.kind.into(),
        node: node.into(),
        op: op.id(),
        title: op.title.into(),
        resource,
        created: now(),
        expires: now() + 900,
        boot: s.control.boot.0,
        fingerprint: hash.clone(),
        summary: details,
        resolved_by: None,
        result: None,
        state: if mode == Mode::Ask {
            "pending"
        } else {
            "running"
        }
        .into(),
    };
    let request = Pending {
        actor: fresh,
        operation: op,
        data,
        expires: receipt.expires,
        snapshot: stamp,
    };
    {
        let mut pending = s.control.gate.lock().await;
        pending.retain(|_, r| r.expires > now());
        if let Some(existing) = load(s, id).await? {
            return repeat(existing);
        }
        // A member's access could change while a remote plan was prepared.
        a.refresh(s).await?;
        if mode == Mode::Ask {
            ensure!(pending.len() < 64, "Очередь подтверждений заполнена")
        }
        receipt.save(s).await?;
        if mode == Mode::Ask {
            pending.insert(id, request);
            drop(pending);
            s.node
                .db
                .audit(
                    "operation",
                    format!(
                        "Запрошено подтверждение · {} · {} · {node}",
                        a.name, op.title
                    ),
                )
                .await?;
            return Ok(Prepared::Saved(receipt.public(s)));
        }
    }
    Ok(Prepared::Run(Box::new((receipt, request))))
}

async fn run(
    s: &Web,
    mut record: Receipt,
    request: Pending,
    human: Option<Grant>,
) -> Result<Value> {
    // Finish and persist even if the caller drops the HTTP connection.
    let web = s.clone();
    tokio::spawn(Trace::current().scope(async move {
        let issuing = request.operation.name == "client-issue";
        let result = async {
            let actor = request.actor.refresh(&web).await?;
            let current =
                authorize(&web, &actor, request.operation, &record.node, &request.data).await?;
            ensure!(current == Mode::Allow || human.is_some(), Denied);
            if let Some(g) = &human {
                ensure!(
                    !*g.revoked.borrow() && g.expires > now() && request.expires > now(),
                    "Подтверждение устарело"
                );
                ensure!(
                    snapshot(
                        &web,
                        &record.node,
                        request.operation,
                        &request.data,
                        &record.resource
                    )
                    .await?
                    .0 == request.snapshot,
                    "Параметры объекта изменились. Запросите новый план"
                );
            }
            Trace::user(&actor.name);
            Trace::method(if actor.kind == "key" {
                "API"
            } else {
                "Панель"
            });
            let value = execute(
                &web,
                &actor,
                request.operation,
                &record.node,
                request.data,
                human.as_ref(),
                &[],
            )
            .await?;
            if actor.kind == "trigger" && request.operation.name == "service-restart" {
                super::automation::verify_restart(&web, actor.id).await?;
            }
            Ok::<_, anyhow::Error>(value)
        }
        .await;
        record.state = if result.is_ok() { "done" } else { "failed" }.into();
        if let Ok(value) = &result {
            // The one-time response may include private parameters. Keep only
            // status fields and a reference to the resulting object for retries.
            let mut out = json!({});
            for key in [
                "ok",
                "applied",
                "updated",
                "available",
                "running",
                "removed",
                "cleanup_pending",
            ] {
                if value[key].is_boolean() || value[key].is_number() {
                    out[key] = value[key].clone()
                }
            }
            if value["runtime"]["release"].is_string() {
                out["release"] = value["runtime"]["release"].clone()
            }
            if record.op == "node.dependency-branch" {
                out = json!({"branch":value["branch"],"commit":value["commit"],
                    "verified":value["verified"],"base_current":value["base_current"]});
            }
            if request.operation.name == "dependency-apply" {
                out["release"] = value["release"].clone();
                out["revision"] = value["revision"].clone();
                out["healthy"] = value["healthy"].clone();
            }
            record.result = Some(out)
        } else {
            record.result =
                Some(json!({"error":"Операция не выполнена. Проверьте права, версию и журнал."}))
        }
        record.save(&web).await?;
        if record.kind == "trigger" {
            super::automation::decision_result(&web, record.actor_id, record.id, &record.state)
                .await?;
        }
        web.node
            .db
            .audit(
                "operation",
                format!(
                    "{} · {} · {} · {}",
                    record.actor,
                    record.node,
                    record.title,
                    if result.is_ok() {
                        "выполнено"
                    } else {
                        "ошибка"
                    }
                ),
            )
            .await?;
        let mut view = record.public(&web);
        if issuing {
            // Only the approving human's live session receives the one-time
            // credential. It is not part of the persisted result or status.
            let g = human
                .as_ref()
                .context("Требуется подтверждение владельца")?;
            ensure!(
                !*g.revoked.borrow() && g.expires > now(),
                "Сеанс завершён. Проверьте список клиентов"
            );
            let mut value = result?;
            view["one_time"] = value["one_time"].take();
        } else if human.is_none() {
            view["result"] = result?;
        } else {
            result?;
        }
        Ok(view)
    }))
    .await?
}

pub(super) async fn decide(s: &Web, g: &Grant, data: &Value) -> Result<Value> {
    let id = Uuid::parse_str(text(data, "id")?)?;
    let approve = data["approve"]
        .as_bool()
        .context("Подтвердите или отклоните действие")?;
    let mut pending = s.control.gate.lock().await;
    ensure!(!*g.revoked.borrow() && g.expires > now(), Denied);
    let mut record = load(s, id).await?.context("Нет запроса")?;
    ensure!(
        Some(record.actor_id) != g.member,
        "Нельзя согласовать собственный запрос"
    );
    ensure!(
        record.effective(s) == "pending",
        "Запрос устарел или уже рассмотрен"
    );
    let pending_request = pending
        .get(&id)
        .context("План недоступен. Запросите его заново")?;
    ensure!(pending_request.expires > now(), "Срок запроса истёк");
    let write = if approve && record.op == "node.dependency-branch" {
        Some(crate::dependency_edit::owner_grant(data)?)
    } else {
        None
    };
    record.resolved_by = Some(g.owner.clone());
    record.state = if approve { "running" } else { "rejected" }.into();
    record.save(s).await?;
    let mut request = pending.remove(&id).context("План устарел")?;
    if let Some(access) = write {
        request.data["write"] = access;
    }
    drop(pending);
    s.node
        .db
        .audit(
            "operation",
            format!(
                "{} · {} · {}",
                g.owner,
                if approve {
                    "Одобрено"
                } else {
                    "Отклонено"
                },
                record.title
            ),
        )
        .await?;
    if !approve {
        if record.kind == "trigger" {
            super::automation::decision_result(s, record.actor_id, record.id, &record.state)
                .await?;
        }
        return Ok(record.public(s));
    }
    run(s, record, request, Some(g.clone())).await
}

/// Keep session, durable receipt and in-memory revocation together even
/// when the browser drops the connection during a directory change.
pub(super) async fn team(s: &Web, g: &Grant, data: Value, nodes: Value) -> Result<Value> {
    let s = s.clone();
    let g = g.clone();
    tokio::spawn(Trace::current().scope(async move {
        let mut pending = s.control.gate.lock().await;
        let requests = pending
            .iter()
            .filter(|(_, r)| r.actor.kind == "user" && r.expires > now())
            .map(|(id, r)| (*id, r.actor.id))
            .collect::<Vec<_>>();
        let (reply, cancelled) = s.auth.team(&g, &data, &nodes, &requests).await?;
        pending.retain(|id, r| r.expires > now() && !cancelled.contains(id));
        Ok(reply)
    }))
    .await?
}

pub(super) async fn inbox(s: &Web, g: &Grant, owner: bool, data: &Value) -> Result<Value> {
    let key = format!(
        "inbox-seen:{}",
        g.member
            .map(|id| id.to_string())
            .unwrap_or_else(|| "owner".into())
    );
    let mut records = s.node.db.list::<Receipt>("receipt:").await?;
    records.retain(|r| owner || Some(r.actor_id) == g.member);
    records.sort_by_key(|r| std::cmp::Reverse(r.created));
    let mut messages = Vec::new();
    let viewer = if g.member.is_some() {
        Some(s.auth.current_member(g).await?)
    } else {
        None
    };
    {
        for event in s.node.db.events(None, 60).await? {
            if !owner
                && !(event["kind"] == "update"
                    && viewer.as_ref().is_some_and(|viewer| {
                        let id = field(&event, "target");
                        viewer.assignments().any(|(_, p)| {
                            p.permits(id, "")
                                && crate::permission::lookup("panel", "update-center")
                                    .is_some_and(|op| p.mode_for(op, id, "") == Mode::Allow)
                        })
                    }))
            {
                continue;
            }
            if matches!(
                field(&event, "kind"),
                "update" | "error" | "deploy" | "security" | "alert" | "backup" | "schedule"
            ) {
                let target = field(&event, "target");
                let node = if event["kind"] == "update"
                    && (target == "local" || Uuid::parse_str(target).is_ok())
                {
                    target
                } else {
                    ""
                };
                let destination = if event["actor"] == "advisory" {
                    "security"
                } else {
                    ""
                };
                messages.push(json!({"id":format!("event-{}",event["id"]),"created":event["ts"],"title":event["message"],"kind":event["kind"],"state":"info","node":node,"destination":destination}));
            }
        }
    }
    let mut visible = 0;
    for r in records {
        if r.effective(s) != "pending" && visible >= 120 {
            continue;
        }
        visible += 1;
        let mut row = r.public(s);
        row["id"] = json!(format!("{}-{}", r.id, r.effective(s)));
        row["can_decide"] =
            json!(owner && Some(r.actor_id) != g.member && r.effective(s) == "pending");
        messages.push(row);
    }
    messages.sort_by_key(|v| std::cmp::Reverse(v["created"].as_i64().unwrap_or_default()));
    let ids = messages
        .iter()
        .map(|m| field(m, "id").to_owned())
        .collect::<BTreeSet<_>>();
    let mut seen = s
        .node
        .db
        .load::<BTreeSet<String>>(&key)
        .await?
        .unwrap_or_default();
    seen.retain(|id| ids.contains(id));
    match field(data, "action") {
        "read-all" => {
            seen = ids;
            s.node.db.save(&key, &seen).await?
        }
        "read" => {
            let id = text(data, "id")?;
            ensure!(ids.contains(id), "Уведомление не найдено");
            seen.insert(id.to_owned());
            s.node.db.save(&key, &seen).await?
        }
        "" | "list" => {}
        _ => bail!("Неизвестное действие с уведомлением"),
    }
    let mut unread = 0;
    let mut decisions = 0;
    for row in &mut messages {
        let read = seen.contains(field(row, "id"));
        if !read {
            unread += 1;
        }
        if row["can_decide"] == true {
            decisions += 1;
        }
        row["read"] = json!(read);
    }
    if data["summary"] == true {
        return Ok(json!({"unread":unread,"decisions":decisions}));
    }
    Ok(json!({"unread":unread,"decisions":decisions,"items":messages}))
}
