//! Match service CPU only to the same measurement window as the host point.
//! No process scan is performed as a result of a chart interaction.
use super::*;
use std::collections::BTreeSet;

const LIMIT: usize = 24;
pub(super) struct Window {
    at: i64,
    span: f64,
    cpu: Option<f64>,
    cores: usize,
    top: Vec<(String, f64)>,
    recorded: usize,
}
impl Window {
    pub(super) fn from_sample(s: &Snapshot, history: &BTreeSet<String>) -> Self {
        let mut values = s
            .services
            .iter()
            .filter(|(id, _)| {
                (id.starts_with("docker:") || id.starts_with("systemd:")) && history.contains(*id)
            })
            .filter_map(|(id, v)| Some((id, v.cpu?)))
            .collect::<Vec<_>>();
        let recorded = values.len();
        let compare =
            |a: &(&String, f64), b: &(&String, f64)| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0));
        if recorded > LIMIT {
            values.select_nth_unstable_by(LIMIT, compare);
            values.truncate(LIMIT);
        }
        values.sort_unstable_by(compare);
        Self {
            at: s.ts,
            span: s.interval.unwrap_or_default(),
            cpu: s.usage.cpu,
            cores: s.logical_cpus,
            top: values.into_iter().map(|(id, v)| (id.clone(), v)).collect(),
            recorded,
        }
    }
    fn view(&self) -> Value {
        let rows = self
            .top
            .iter()
            .map(|(id, cpu)| entry_view(id, *cpu, self.cores))
            .collect::<Vec<_>>();
        json!({"from":self.at-self.span.round() as i64,"to":self.at,"seconds":self.span,"samples":1,
            "cores":self.cores,"recorded":self.recorded,"items":rows,"partial":self.recorded>rows.len(),"sample":true,"cpu":self.cpu})
    }
}
fn entry_view(id: &str, cpu: f64, cores: usize) -> Value {
    json!({"id":id,"core":cpu,"host":(cores>0).then(||cpu/cores as f64)})
}

pub(super) fn quota() -> Option<f64> {
    let group = read("/proc/self/cgroup");
    let path = group.lines().find_map(|line| line.strip_prefix("0::/"))?;
    if path.split('/').any(|p| matches!(p, ".." | ".")) {
        return None;
    }
    let root = Path::new("/sys/fs/cgroup");
    let dir = root.join(path);
    dir.ancestors()
        .take_while(|d| d.starts_with(root))
        .filter_map(|d| {
            let text = read(d.join("cpu.max"));
            let (limit, period) = text.trim().split_once(' ')?;
            let value = limit.parse::<f64>().ok()? / period.parse::<f64>().ok()?;
            (value > 0. && value.is_finite()).then_some(value)
        })
        .min_by(f64::total_cmp)
}

impl Metrics {
    pub(crate) async fn interval(&self, data: &Value) -> Result<Value> {
        let ts = data["ts"].as_i64().unwrap_or_default();
        let step = data["step"].as_i64().unwrap_or_default();
        ensure!(
            (now() - 90 * 86400..=now() + 60).contains(&ts),
            crate::language::Msg("server.ops.cpu_period")
        );
        let empty = || json!({"items":[],"partial":true,"recorded":0});
        if data["sample"] == true {
            return Ok(self
                .windows
                .read()
                .await
                .iter()
                .rev()
                .find(|w| {
                    w.at == ts && w.span > 0. && w.span <= 35. && w.cores > 0 && w.cpu.is_some()
                })
                .map_or_else(empty, Window::view));
        }
        ensure!(
            matches!(step, 60 | 600 | 3600) && ts % step == 0,
            crate::language::Msg("server.ops.interval")
        );
        let (cores, coverage) = {
            let s = self.latest.borrow();
            (
                s.logical_cpus,
                ts >= s.capacity_since.max(s.ts.saturating_sub(s.uptime as i64)),
            )
        };
        // A reboot or CPU hot-plug can change capacity. Never use today's denominator
        // before a known change.
        if !coverage || cores == 0 {
            return Ok(empty());
        }
        let resolution = if step == 3600 { 3600 } else { 60 };
        let end = ts + step;
        let pending = self.pending.read().await;
        let extra = pending
            .iter()
            .filter(|b| resolution == 60 && b.ts >= ts && b.ts < end)
            .flat_map(|b| {
                b.values
                    .iter()
                    .map(move |(name, m)| json!([name, b.ts, m.comparable_cpu(), m.duration]))
            })
            .collect::<Vec<_>>();
        let result = self.db.run(move |db| {
            // Equal total duration alone is insufficient. A service might have
            // data for minute 2 of a gap when the host only measured minute 1.
            let mut query = db.prepare_cached(
                "WITH buckets AS (
                    SELECT series,ts,cpu,elapsed FROM samples
                    WHERE resolution=?1 AND ts>=?2 AND ts<?3
                    UNION ALL SELECT value->>0,value->>1,value->>2,value->>3 FROM json_each(?4)
                ), measured AS (
                    SELECT series,ts,sum(elapsed) span,sum(cpu*elapsed) cost
                    FROM buckets WHERE cpu IS NOT NULL AND elapsed>0 GROUP BY series,ts
                ), host AS (
                    SELECT ts,span,cost FROM measured WHERE series='host'
                ), totals AS (
                    SELECT count(*) n,coalesce(sum(span),0) span,sum(cost)/sum(span) cpu FROM host
                ), services AS (
                    SELECT s.series,count(*) n,sum(s.cost)/sum(s.span) mean,
                           count(h.ts) matches
                    FROM measured s LEFT JOIN host h ON s.ts=h.ts AND abs(s.span-h.span)<0.01
                    WHERE s.series LIKE 'docker:%' OR s.series LIKE 'systemd:%'
                    GROUP BY s.series
                )
                SELECT s.series,s.mean,s.n,s.matches,h.n,h.span,h.cpu
                FROM totals h LEFT JOIN services s ON true
                ORDER BY s.mean DESC,s.series LIMIT 2049"
            )?;
            let mut cursor = query.query(params![resolution,ts,end,serde_json::to_string(&extra)?])?;
            let mut values = Vec::new();
            let (mut matched,mut total,mut seconds,mut host_cpu)=(0,0,0.,None);
            let mut incomplete = false;
            while let Some(row) = cursor.next()? {
                total = row.get::<_,i64>(4)?;
                seconds = row.get::<_,f64>(5)?;
                host_cpu = row.get::<_,Option<f64>>(6)?;
                let Some(id) = row.get::<_,Option<String>>(0)? else {break};
                if row.get::<_,i64>(2)? != total || row.get::<_,i64>(3)? != total {
                    incomplete = true;
                    continue
                }
                matched += 1;
                if values.len() < LIMIT {
                    values.push(entry_view(&id,row.get(1)?,cores));
                }
            }
            Ok(json!({"from":ts,"to":end,"seconds":seconds,"samples":total,"cores":cores,"recorded":matched,
                "partial":incomplete||total*resolution<step||(seconds-step as f64).abs()>step as f64*0.05||matched>values.len(),
                "items":values,"cpu":host_cpu,"sample":false}))
        }).await;
        drop(pending);
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_measurements_are_bounded_and_exclude_unrecorded_and_parent_series() {
        let mut sample = Snapshot {
            ts: now(),
            interval: Some(10.),
            logical_cpus: 4,
            ..Default::default()
        };
        for index in 0..30 {
            sample.services.insert(
                format!("docker:worker-{index}"),
                Usage {
                    cpu: Some(index as f64),
                    ..Default::default()
                },
            );
        }
        sample.services.insert(
            "bundle:shop".into(),
            Usage {
                cpu: Some(120.),
                ..Default::default()
            },
        );
        let history = sample.services.keys().cloned().collect();
        sample.services.insert(
            "systemd:today.service".into(),
            Usage {
                cpu: Some(100.),
                ..Default::default()
            },
        );
        let view = Window::from_sample(&sample, &history).view();
        assert_eq!(view["recorded"], 30);
        assert_eq!(view["partial"], true);
        assert_eq!(view["items"].as_array().unwrap().len(), LIMIT);
        assert_eq!(view["items"][0]["id"], "docker:worker-29");
        assert_eq!(view["items"][23]["host"], 1.5);
        assert_eq!(
            Window::from_sample(&sample, &BTreeSet::new()).view()["items"],
            json!([])
        );
    }

    #[tokio::test]
    async fn mismatched_minutes_are_not_comparable_even_when_totals_match() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let m = Metrics::new(db.clone());
        let at = now() / 600 * 600 - 600;
        m.latest.send_replace(Arc::new(Snapshot {
            ts: now(),
            uptime: 3600,
            logical_cpus: 4,
            ..Default::default()
        }));
        db.run(move |c| {
            c.execute(
                "INSERT INTO samples(resolution,ts,series,cpu,elapsed) VALUES
            (60,?1,'host',1.4,60),(60,?1+60,'docker:wrong',20,60),
            (60,?1,'docker:measured-zero',0,60)",
                [at],
            )?;
            Ok(())
        })
        .await?;
        let rows = m.interval(&json!({"ts":at,"step":600})).await?;
        assert_eq!(rows["partial"], true);
        assert_eq!(rows["recorded"], 1);
        assert_eq!(rows["items"][0]["id"], "docker:measured-zero");
        assert_eq!(rows["items"][0]["host"], 0.);
        assert_eq!(rows["cpu"], 1.4);
        m.latest.send_replace(Arc::new(Snapshot {
            ts: now(),
            uptime: 3600,
            logical_cpus: 2,
            capacity_since: at + 1,
            ..Default::default()
        }));
        assert_eq!(
            m.interval(&json!({"ts":at,"step":600})).await?["items"],
            json!([])
        );
        assert!(m.interval(&json!({"ts":at+1,"step":600})).await.is_err());
        assert!(m.interval(&json!({"ts":at,"step":10})).await.is_err());
        m.latest.send_replace(Arc::new(Snapshot {
            ts: now(),
            uptime: 1,
            logical_cpus: 8,
            ..Default::default()
        }));
        assert_eq!(
            m.interval(&json!({"ts":at,"step":60})).await?["items"],
            json!([])
        );
        Ok(())
    }
    #[tokio::test]
    async fn disappearing_cpu_counter_keeps_memory_but_never_invents_a_full_sample() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let m = Metrics::new(db.clone());
        let at = now() / 60 * 60 - 120;
        m.latest.send_replace(Arc::new(Snapshot {
            ts: now(),
            uptime: 3600,
            logical_cpus: 4,
            ..Default::default()
        }));
        let mut b = Batch {
            ts: at,
            ..Default::default()
        };
        let service = b.values.entry("docker:partial".into()).or_default();
        for cpu in [Some(12.), None] {
            service.push(
                &Usage {
                    cpu,
                    ram: Some(1024),
                    ..Default::default()
                },
                30.,
            );
        }
        b.values.entry("host".into()).or_default().push(
            &Usage {
                cpu: Some(10.),
                ..Default::default()
            },
            60.,
        );
        m.pending.write().await.push(Arc::new(b));
        for saved in [false, true] {
            if saved {
                m.flush().await?;
            }
            let service = m.history("docker:partial", 3600).await?;
            assert_eq!(service[0].usage.cpu, None);
            assert_eq!(service[0].usage.ram, Some(1024));
            let out = m.interval(&json!({"ts":at,"step":60})).await?;
            assert_eq!(out["items"], json!([]));
            assert_eq!(out["seconds"], 60.);
        }
        Ok(())
    }

    #[tokio::test]
    async fn consumers_need_matching_history_and_denominators() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let m = Metrics::new(db.clone());
        let at = now() / 60 * 60 - 120;
        let mut s = Snapshot {
            ts: at + 120,
            uptime: 3600,
            logical_cpus: 4,
            ..Default::default()
        };
        s.services.insert(
            "docker:now".into(),
            Usage {
                cpu: Some(99.),
                ..Default::default()
            },
        );
        m.latest.send_replace(Arc::new(s));
        let mut b = Batch {
            ts: at,
            ..Default::default()
        };
        for (name, cpu, seconds) in [
            ("host", 25., 60.),
            ("docker:worker", 100., 60.),
            ("systemd:bot.service", 100. / 30., 60.),
            ("docker:partial", 90., 10.),
            ("bundle:shop", 100., 60.),
        ] {
            b.values.entry(name.into()).or_default().push(
                &Usage {
                    cpu: Some(cpu),
                    ..Default::default()
                },
                seconds,
            );
        }
        Batch::save_all(&db, vec![Arc::new(b)]).await?;
        let out = m.interval(&json!({"ts":at,"step":60})).await?;
        assert_eq!(out["recorded"], 2);
        assert_eq!(out["partial"], true);
        assert_eq!(out["items"][0]["host"], 25.);
        assert!((out["items"][1]["host"].as_f64().unwrap() - 0.833333).abs() < 0.00001);
        assert!(!out.to_string().contains("docker:now"));
        for missing in [
            json!({"ts":at+60,"step":60}),
            json!({"ts":at,"sample":true}),
        ] {
            assert_eq!(m.interval(&missing).await?["items"], json!([]));
        }
        Ok(())
    }
}
