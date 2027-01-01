use super::*;
use std::cell::RefCell;

struct Docker {
    key: String,
    marker: String,
    containers: BTreeMap<String, String>,
    network: Option<String>,
    volumes: BTreeSet<String>,
    tags: BTreeMap<String, String>,
    deny: String,
    stale: bool,
}

impl Docker {
    fn new(trial: &Trial) -> Self {
        Self {
            key: trial.key.clone(),
            marker: trial.marker.clone(),
            containers: trial
                .tags
                .iter()
                .map(|t| (digest(t), t.to_owned()))
                .collect(),
            network: Some(digest("internal")),
            volumes: trial
                .volumes
                .iter()
                .cloned()
                .chain(["unrelated_db".to_owned()])
                .collect(),
            tags: trial.pins.clone(),
            deny: String::new(),
            stale: false,
        }
    }

    fn call(&mut self, args: &[&str]) -> Result<String> {
        let key = &self.key;
        let mut labels = json!({(PROJECT):key});
        if !self.marker.is_empty() {
            labels[LABEL] = json!(self.marker);
        }
        let subject = *args.last().unwrap();
        ensure!(
            self.deny != subject && self.deny != "offline",
            "temporary failure"
        );
        Ok(match args {
            ["ps", "--all", "--quiet", "--no-trunc", "--filter", project] => {
                assert_eq!(*project, format!("label={PROJECT}={key}"));
                self.containers
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            ["network", "ls", "--quiet", "--no-trunc", "--filter", name] => {
                assert_eq!(*name, format!("name={key}_"));
                self.network.clone().unwrap_or_default()
            }
            ["volume", "ls", "--quiet", "--filter", name] => {
                assert_eq!(*name, format!("name={key}_"));
                self.volumes
                    .iter()
                    .filter(|v| v.starts_with(key))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            [
                "image",
                "ls",
                "--no-trunc",
                "--format",
                _,
                "--filter",
                reference,
            ] => {
                assert_eq!(*reference, format!("reference={key}:*"));
                self.tags
                    .iter()
                    .map(|(tag, pin)| format!("{tag}|{pin}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            ["container", "inspect", ..] => {
                let tag = &self.containers[subject];
                format!("{}|{tag}|{labels}", self.tags[tag])
            }
            ["network", "inspect", ..] => {
                assert_eq!(self.network.as_deref(), Some(subject));
                labels["com.docker.compose.network"] = json!("default");
                json!({"Name":format!("{key}_default"),"Labels":labels,"Internal":true,"Containers":{}}).to_string()
            }
            ["volume", "inspect", ..] => {
                assert!(self.volumes.contains(subject));
                labels["com.docker.compose.volume"] =
                    json!(subject.strip_prefix(&format!("{key}_")).unwrap());
                json!({"Name":subject,"Labels":labels,"Driver":"local","Scope":"local",
                    "Mountpoint":format!("/fixture/{subject}/_data"),"CreatedAt":"test"})
                .to_string()
            }
            ["image", "inspect", ..] => self.tags[subject].clone(),
            ["container", "rm", "--force", "--volumes", _] => {
                self.containers.remove(subject).unwrap()
            }
            ["network", "rm", _] => {
                assert!(self.containers.is_empty());
                self.network.take().unwrap()
            }
            ["volume", "rm", _] => {
                assert!(self.volumes.remove(subject));
                subject.to_owned()
            }
            ["image", "rm", "--no-prune", _] if self.stale => String::new(),
            ["image", "rm", "--no-prune", _] => self.tags.remove(subject).unwrap(),
            _ => panic!("unexpected Docker call {args:?}"),
        })
    }
}

fn example() -> Trial {
    Trial::new(
        &Snapshot {
            id: "shop:prod".into(),
            snapshot: digest("backup"),
            volumes: vec!["db".into(), "uploads".into()],
            ..Default::default()
        },
        &BTreeMap::from([
            ("db".into(), format!("sha256:{}", digest("db"))),
            ("app".into(), format!("sha256:{}", digest("app"))),
        ]),
    )
}

#[tokio::test]
async fn retry_partial_cleanup_does_not_confuse_absence_with_failure() -> Result<()> {
    for legacy in [false, true] {
        let base = tempfile::tempdir()?;
        let mut trial = example();
        let key = trial.key.clone();
        let work = base.path().join(&key);
        fs::create_dir(&work)?;
        if legacy {
            trial.marker.clear();
            trial.cleanup_pending = false;
        }
        let engine = RefCell::new(Docker::new(&trial));
        if legacy {
            trial.pins.clear();
        }
        trial.save(&work)?;
        let run = async |args: &[&str]| engine.borrow_mut().call(args);
        assert!(ensure_empty(&key, &run).await.is_err());
        let published = trials(base.path())?;
        assert_eq!(published.len(), 1);
        assert_eq!(published[0]["cleanup_pending"], !legacy);
        assert!(published[0].get("marker").is_none() && published[0].get("pins").is_none());
        engine.borrow_mut().deny = "offline".into();
        assert!(cleanup(&work, &mut trial, &run).await.is_err());
        assert!(Trial::load(base.path(), &key)?.cleanup_pending);
        assert_eq!(engine.borrow().containers.len(), 2);

        // First volume disappears and the second removal fails.
        engine.borrow_mut().deny.clear();
        let volume = trial.volumes[1].clone();
        let failed_volume = async |args: &[&str]| {
            ensure!(args != ["volume", "rm", &volume], "busy");
            engine.borrow_mut().call(args)
        };
        assert!(cleanup(&work, &mut trial, failed_volume).await.is_err());
        assert!(engine.borrow().containers.is_empty());
        assert_eq!(
            engine.borrow().volumes,
            BTreeSet::from(["unrelated_db".into(), volume])
        );
        let mut trial = Trial::load(base.path(), &key)?;
        assert_eq!(trial.pins.len(), 2);
        // Retry reaches tag removal. Only the second tag survives.
        let tag = trial.tags[1].clone();
        engine.borrow_mut().deny = tag.clone();
        assert!(cleanup(&work, &mut trial, &run).await.is_err());
        assert_eq!(engine.borrow().tags.keys().collect::<Vec<_>>(), vec![&tag]);
        engine.borrow_mut().deny.clear();
        engine.borrow_mut().stale = true;
        assert!(cleanup(&work, &mut trial, &run).await.is_err());
        assert!(work.join("trial.json").is_file());
        engine.borrow_mut().stale = false;
        cleanup(&work, &mut trial, &run).await?;
        ensure_empty(&key, &run).await?;
        assert!(!work.exists());
        assert_eq!(
            engine.borrow().volumes,
            BTreeSet::from(["unrelated_db".into()])
        );
    }
    Ok(())
}

#[tokio::test]
async fn foreign_replacements_are_preserved_before_any_removal() -> Result<()> {
    let base = tempfile::tempdir()?;
    let mut trial = example();
    let work = base.path().join(&trial.key);
    fs::create_dir(&work)?;
    trial.save(&work)?;
    let engine = RefCell::new(Docker::new(&trial));
    let run = async |args: &[&str]| engine.borrow_mut().call(args);
    engine.borrow_mut().marker = "foreign".into();
    assert!(cleanup(&work, &mut trial, &run).await.is_err());
    engine.borrow_mut().marker.clone_from(&trial.marker);
    trial
        .stamps
        .insert(trial.volumes[0].clone(), digest("another-volume"));
    assert!(cleanup(&work, &mut trial, &run).await.is_err());
    trial.stamps.clear();
    engine.borrow_mut().tags.insert(
        trial.tags[0].clone(),
        format!("sha256:{}", digest("different")),
    );
    assert!(cleanup(&work, &mut trial, &run).await.is_err());
    assert_eq!(engine.borrow().containers.len(), 2);
    assert_eq!(engine.borrow().volumes.len(), 3);
    assert_eq!(engine.borrow().tags.len(), 2);
    assert!(Trial::load(base.path(), &trial.key)?.cleanup_pending);
    trial.tags[0] = "unrelated:latest".into();
    trial.save(&work)?;
    assert!(Trial::load(base.path(), &trial.key).is_err());
    Ok(())
}
