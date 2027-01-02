//! Structured history over the existing event log. Project credentials,
//! variables, commands, headers and request log records are not copied here.
use crate::{deploy::Deployment, node::Node, now, util::field};
use anyhow::{Result, ensure};
use rusqlite::params;
use serde_json::{Value, json};

pub fn instance(item: &Deployment) -> Value {
    let c = &item.config;
    let r = &item.runtime;
    let mut value = json!({"running":r.running,"release":r.release,"port":c.port,"publish":c.publish,"bind":c.bind,"public":c.direct_public,
        "domains":c.domains,"ports":c.ports,"cpu":c.cpu,"memory":c.memory,"template":c.template,"redirect":c.redirect_aliases});
    if let Some(tag) = &c.image_tag {
        value["image_tag"] = json!(tag);
    } else if crate::dependencies::tag(&c.version) {
        value["version"] = json!(c.version);
    }
    if r.revision.len() >= 12 && r.revision.bytes().all(|v| v.is_ascii_hexdigit()) {
        value["commit"] = json!(r.revision);
    }
    value
}
pub fn delta(before: &Value, after: &Value) -> Value {
    let mut rows = Vec::new();
    for key in [
        "running",
        "release",
        "commit",
        "version",
        "image_tag",
        "template",
        "domains",
        "redirect",
        "port",
        "bind",
        "publish",
        "public",
        "ports",
        "cpu",
        "memory",
        "monitor",
        "manage",
        "restart",
        "state",
        "enabled",
        "autostart",
        "cpu_percent",
        "memory_high",
        "memory_max",
        "tasks_max",
        "sub",
        "kernel",
        "packages",
        "available",
    ] {
        if before[key] != after[key] {
            rows.push(json!({"field":key,"before":before[key],"after":after[key]}));
        }
    }
    if rows.is_empty() {
        Value::Null
    } else {
        Value::Array(rows)
    }
}

fn window(data: &Value) -> Result<(i64, i64)> {
    let end = data["to"].as_i64().unwrap_or_else(now);
    let start = data["from"]
        .as_i64()
        .unwrap_or_else(|| end.saturating_sub(86400));
    ensure!(
        start >= 0 && end >= start && end <= now() + 86400 && end - start <= 90 * 86400,
        crate::language::Msg("server.ops.interval_days")
    );
    Ok((start, end))
}

pub async fn query(node: &Node, data: Value) -> Result<Value> {
    let (from, to) = window(&data)?;
    let target = field(&data, "target").to_owned();
    let project = field(&data, "project").to_owned();
    let outcome = field(&data, "outcome").to_owned();
    let actor = field(&data, "actor").to_owned();
    let kind = field(&data, "kind").to_owned();
    ensure!(
        project.is_empty() || crate::deploy::slug(&project),
        crate::language::Msg("server.ops.project_name")
    );
    ensure!(
        [&target, &outcome, &kind, &actor]
            .iter()
            .all(|v| v.len() <= 160),
        crate::language::Msg("server.ops.filter")
    );
    let before = data["before"].as_i64().unwrap_or(i64::MAX);
    let limit = data["limit"].as_u64().unwrap_or(75).clamp(1, 100) as usize;
    let series = if target.starts_with("docker:") || target.starts_with("systemd:") {
        target.clone()
    } else if target.is_empty() && project.is_empty() {
        "host".to_owned()
    } else if let Ok(item) = node.deployment(&target).await {
        item.runtime
            .primary
            .or_else(|| item.runtime.targets.first().cloned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    node.db.run(move|c|{
        let first:Option<i64>=c.query_row("SELECT min(ts) FROM events WHERE (?1='' OR target=?1) AND (?2='' OR substr(target,1,length(?2)+1)=?2||':')",params![target,project],|r|r.get(0))?;
        let mut stmt=c.prepare_cached("SELECT id,ts,kind,target,actor,outcome,login,method,message,reason,changes,meta
          FROM events LEFT JOIN event_text ON event_id=events.id WHERE ts BETWEEN ?1 AND ?2 AND id<?3
          AND (?4='' OR target=?4 OR (target='docker' AND kind='observation' AND ?4 LIKE 'docker:%')) AND (?5='' OR substr(target,1,length(?5)+1)=?5||':')
          AND (?6='' OR outcome=?6) AND (?7='' OR actor=?7 OR login=?7 OR method=?7)
          AND (?8='' OR kind=?8) ORDER BY id DESC LIMIT ?9")?;
        let rows=stmt.query_map(params![from,to,before,target,project,outcome,actor,kind,limit as i64+1],|row|{
            let changes:Option<String>=row.get(10)?;
            let info=changes.and_then(|s|serde_json::from_str::<Value>(&s).ok());
            Ok(crate::store::with_event_text(json!({"id":row.get::<_,i64>(0)?,"ts":row.get::<_,i64>(1)?,"kind":row.get::<_,String>(2)?,"target":row.get::<_,Option<String>>(3)?,
                "actor":row.get::<_,Option<String>>(4)?,"outcome":row.get::<_,Option<String>>(5)?,"login":row.get::<_,Option<String>>(6)?,
                "method":row.get::<_,Option<String>>(7)?,"message":row.get::<_,String>(8)?,"reason":row.get::<_,Option<String>>(9)?,"changes":info}),crate::store::event_metadata(row,11)?))
        })?;
        let mut items=rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let more=items.len()>limit;
        items.truncate(limit);
        let mut remaining=650*1024;
        let mut trimmed=false;
        for (i,item) in items.iter().enumerate(){
            let size=item.to_string().len();
            if size>remaining{items.truncate(i);trimmed=true;break}
            remaining-=size;
        }
        let cursor=if more||trimmed{items.last().and_then(|r|r["id"].as_i64())}else{None};
        let coverage=if series.is_empty(){Value::Null}else{
            let period=if to-from>48*3600{3600}else{60};
            let mut query=c.prepare_cached("SELECT ts FROM samples WHERE series=?1 AND resolution=?2 AND ts BETWEEN ?3 AND ?4 ORDER BY ts")?;
            let times=query.query_map(params![series,period,from,to],|r|r.get::<_,i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let gaps=times.windows(2).filter(|pair|pair[1]-pair[0]>period*2).map(|p|json!([p[0],p[1]])).take(6).collect::<Vec<_>>();
            json!({"start":times.first(),"end":times.last(),"gaps":gaps,"count":times.len(),"resolution":period})
        };
        Ok(json!({"from":from,"to":to,"items":items,"before":cursor,"first":first,"partial":first.is_none_or(|t|t>from),"coverage":coverage}))
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn filters_before_pagination_keeps_gaps_and_redacts_values() -> Result<()> {
        let d = tempfile::tempdir()?;
        let node = Node::new(
            crate::store::Store::open(&d.path().join("db"))?,
            d.path().into(),
            None,
        );
        let old = json!({"running":true,"memory":64,"env":{"TOKEN":"private"}});
        let new = json!({"running":false,"memory":128,"env":{"TOKEN":"secret"},"command":"bad"});
        let changes = delta(&old, &new);
        assert_eq!(changes.as_array().unwrap().len(), 2);
        for id in ["shop:test", "shop2:prod", "shop:prod"] {
            node.db
                .record_change(
                    "service",
                    Some((id, "observed", "done")),
                    "Состояние",
                    changes.clone(),
                )
                .await?;
        }
        let rows = query(&node, json!({"project":"shop","outcome":"done","limit":1})).await?;
        assert_eq!(rows["items"][0]["target"], "shop:prod");
        assert!(rows["partial"] == true && rows["coverage"].is_null());
        let next = query(&node, json!({"project":"shop","before":rows["before"]})).await?;
        assert_eq!(next["items"].as_array().unwrap().len(), 1);
        assert!(!next.to_string().contains("TOKEN"));
        assert!(window(&json!({"from":-1})).is_err());
        assert_eq!(
            query(&node, json!({"actor":"nobody"})).await?["items"],
            json!([])
        );
        Ok(())
    }
}
