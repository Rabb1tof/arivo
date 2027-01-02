use super::*;
use std::sync::{Arc, Mutex};

tokio::task_local! {pub(super) static HOST: Fixture;}

#[derive(Default)]
struct State {
    port: u16,
    listener: Option<u16>,
    legacy: bool,
    iptables: bool,
    bans: bool,
    chain: bool,
    stopped: bool,
    denied: bool,
    fail_reload: bool,
    config_changed: bool,
    filter_changed: bool,
    on_check: Option<Box<dyn FnOnce() -> Result<()> + Send>>,
    timers: usize,
    reloads: usize,
}

#[derive(Clone)]
pub(crate) struct Fixture {
    file: PathBuf,
    initial: u16,
    state: Arc<Mutex<State>>,
}

impl Fixture {
    pub(crate) fn new(base: &Path, initial: u16) -> Result<Self> {
        let file = base.join(FILE.trim_start_matches('/'));
        fs::create_dir_all(file.parent().unwrap())?;
        Ok(Self {
            file,
            initial,
            state: Arc::new(Mutex::new(State {
                port: initial,
                ..Default::default()
            })),
        })
    }

    pub(crate) async fn scope<F: Future>(&self, f: F) -> F::Output {
        HOST.scope(self.clone(), f).await
    }

    pub(crate) fn port(&self) -> u16 {
        self.state.lock().unwrap().port
    }

    pub(crate) fn fail_next(&self) {
        self.state.lock().unwrap().fail_reload = true;
    }

    pub(crate) fn allowed(&self, yes: bool) {
        self.state.lock().unwrap().denied = !yes;
    }

    pub(crate) fn external_edit(&self) -> Result<()> {
        write_atomic(&self.file, "[sshd]\nport = 9999\n", 0o600)
    }
    pub(crate) fn edit_during_check(&self, file: &Path) {
        let path = file.to_owned();
        self.during_check(move || {
            let body = fs::read_to_string(&path)?;
            write_atomic(&path, format!("{body}# local edit\n"), 0o644)
        });
    }

    pub(crate) fn during_check(&self, hook: impl FnOnce() -> Result<()> + Send + 'static) {
        self.state.lock().unwrap().on_check = Some(Box::new(hook));
    }

    pub(super) fn file(&self) -> PathBuf {
        self.file.clone()
    }

    pub(super) fn authorized(&self) -> bool {
        !self.state.lock().unwrap().denied
    }

    pub(super) fn inactive(&self) -> bool {
        self.state.lock().unwrap().stopped
    }

    pub(super) fn listener(&self) -> u16 {
        self.state
            .lock()
            .unwrap()
            .listener
            .unwrap_or_else(ssh_config::test_listener)
    }

    pub(super) fn idle(&self) -> Result<()> {
        ensure!(!self.state.lock().unwrap().chain, ACTIVE);
        Ok(())
    }

    pub(super) fn status(&self) -> Status {
        let state = self.state.lock().unwrap();
        let action = if state.iptables {
            "iptables-multiport"
        } else {
            "nftables"
        };
        let rules = Rules {
            maxretry: 5,
            findtime: 600,
            bantime: 600,
            action: action.into(),
            port: state.port,
            ..Default::default()
        };
        Status {
            installed: true,
            running: !state.stopped,
            jails_known: true,
            jails: vec!["sshd".into()],
            rules: Some(rules),
            blocked_known: true,
            writable: !state.legacy,
            legacy: state.legacy,
            blocked: if state.bans {
                addresses("192.0.2.19").unwrap()
            } else {
                Vec::new()
            },
            ..Default::default()
        }
    }

    pub(super) fn timer(&self) {
        self.state.lock().unwrap().timers += 1;
    }

    pub(super) fn check_files(&self, raw: &str) -> Result<String> {
        let hook = self.state.lock().unwrap().on_check.take();
        if let Some(run) = hook {
            run()?;
        }
        ensure!(!self.state.lock().unwrap().filter_changed, FILTER);
        ensure!(
            existing()?.unwrap_or(self.initial).to_string() == raw,
            CONFIG
        );
        Ok(digest(if self.state.lock().unwrap().config_changed {
            "changed"
        } else {
            "baseline"
        }))
    }

    pub(super) fn reload(&self) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        assert!(!state.bans && !state.chain && !state.stopped);
        state.port = existing()?.unwrap_or(self.initial);
        state.reloads += 1;
        ensure!(!std::mem::take(&mut state.fail_reload), CONFIG);
        Ok(())
    }
}

fn confirmed(plan: &Value) -> Value {
    json!({"action":"sync-port","prepared":plan["prepared"],"plan":plan["plan"],
        "verified_access":true,"confirm":true,"caller_ip":"192.0.2.1"})
}

async fn availability(root: &Path, status: &Status, ports: &SshPorts) -> Value {
    let mut view = json!(status);
    ports.annotate(status, &mut view);
    annotate(root, status, ports, &mut view).await;
    view["port_sync"].take()
}

fn ports(port: u16) -> SshPorts {
    SshPorts {
        configured: BTreeSet::from([port]),
        listening: BTreeSet::from([port]),
        ..Default::default()
    }
}

const PLAN: &str = "ssh-protection-plan";
const APPLY: &str = "ssh-protection-apply";

async fn request(root: &Path, op: &str, data: Value) -> Result<Value> {
    crate::ssh_access::executor(root, op, &data).await
}

async fn review(root: &Path) -> Result<Value> {
    request(
        root,
        PLAN,
        json!({"action":"sync-port","caller_ip":"192.0.2.1"}),
    )
    .await
}

#[tokio::test]
async fn standalone_change_binds_caller_listener_policy_and_file_without_widening_ban_rights()
-> Result<()> {
    for (iptables, legacy) in [(true, true), (true, false), (false, false)] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let host = Fixture::new(root, 22)?;
        host.state.lock().unwrap().listener = Some(2227);
        host.state.lock().unwrap().legacy = legacy;
        host.state.lock().unwrap().iptables = iptables;
        host.scope(async {
            let view = availability(root, &host.status(), &ports(2227)).await;
            assert_eq!(view["available"], true);
            assert_eq!(view["can_follow"], true);
            assert_eq!(view["current"], 22);
            assert_eq!(view["target"], 2227);
            assert_eq!(view["source"], FILE);
            assert!(absent(&host.file));
            let plan = review(root).await?;
            assert_eq!(
                plan["method"],
                if iptables {
                    "iptables-multiport"
                } else {
                    "nftables"
                }
            );
            assert_eq!(plan["before"], 22);
            assert_eq!(plan["port"], 2227);
            assert!(plan["labels"]["impact"].is_object());
            assert!(absent(&host.file));
            for (name, value) in [
                ("port", json!(2222)),
                ("connected", json!(true)),
                ("caller", json!("root")),
                ("actionstart", json!("unsupported")),
                ("verified_access", json!(false)),
                ("confirm", json!(false)),
                ("caller_ip", json!("192.0.2.2")),
                ("prepared", json!(0)),
                ("plan", json!("../state.json")),
            ] {
                let mut data = confirmed(&plan);
                data[name] = value;
                assert!(request(root, APPLY, data).await.is_err(), "{name}");
            }
            host.allowed(false);
            assert!(review(root).await.is_err());
            assert!(request(root, APPLY, confirmed(&plan)).await.is_err());
            assert_eq!(
                availability(root, &host.status(), &ports(2227)).await["available"],
                false
            );
            host.allowed(true);
            assert_eq!(host.port(), 22);
            assert_eq!(host.state.lock().unwrap().timers, 0);
            let result = request(root, APPLY, confirmed(&plan)).await?;
            assert_eq!(result["applied"], true);
            assert_eq!(result["plan"], plan["plan"]);
            assert_eq!(host.port(), 2227);
            assert_eq!(existing()?, Some(2227));
            assert_eq!(fs::read_to_string(&host.file)?, document(2227));
            assert_eq!(host.status().writable, !legacy);
            assert_eq!(
                availability(root, &host.status(), &ports(2227)).await["available"],
                false
            );
            assert!(review(root).await.is_err());
            assert!(request(root, APPLY, confirmed(&plan)).await.is_err());
            assert!(absent(&root.join(PENDING)));
            assert_eq!(host.state.lock().unwrap().reloads, 1);
            Ok::<_, anyhow::Error>(())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn pending_filter_edits_block_both_plans_and_apply_without_arming_or_reloading() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let host = Fixture::new(root, 22)?;
    host.state.lock().unwrap().listener = Some(2227);
    host.scope(async {
        host.state.lock().unwrap().filter_changed = true;
        let check = availability(root, &host.status(), &ports(2227)).await;
        assert_eq!(check["preliminary"], true);
        assert_eq!(
            crate::problem::detail(&review(root).await.unwrap_err()).key,
            FILTER.0
        );
        assert_eq!(
            crate::problem::detail(&prepare(2227, 2267).await.unwrap_err()).key,
            FILTER.0
        );
        host.state.lock().unwrap().filter_changed = false;
        let valid = review(root).await?;
        host.state.lock().unwrap().filter_changed = true;
        assert_eq!(
            crate::problem::detail(&request(root, APPLY, confirmed(&valid)).await.unwrap_err()).key,
            FILTER.0
        );
        assert!(absent(&root.join(PENDING)) && absent(&host.file));
        assert_eq!(host.port(), 22);
        assert_eq!(host.state.lock().unwrap().timers, 0);
        assert_eq!(host.state.lock().unwrap().reloads, 0);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn no_journal_or_write_when_state_changes_after_review() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let host = Fixture::new(root, 22)?;
    host.state.lock().unwrap().listener = Some(2227);
    host.scope(async {
        for case in ["ban", "chain", "listener", "config", "foreign"] {
            let plan = review(root).await?;
            match case {
                "ban" => host.state.lock().unwrap().bans = true,
                "chain" => host.state.lock().unwrap().chain = true,
                "listener" => host.state.lock().unwrap().listener = Some(2222),
                "config" => host.state.lock().unwrap().config_changed = true,
                _ => host.external_edit()?,
            }
            assert!(
                request(root, APPLY, confirmed(&plan)).await.is_err(),
                "{case}"
            );
            assert!(absent(&root.join(PENDING)));
            assert_eq!(host.port(), 22);
            assert_eq!(host.state.lock().unwrap().timers, 0);
            assert_eq!(host.state.lock().unwrap().reloads, 0);
            if case == "foreign" {
                assert_eq!(fs::read_to_string(&host.file)?, "[sshd]\nport = 9999\n");
                fs::remove_file(&host.file)?;
            }
            let mut state = host.state.lock().unwrap();
            state.bans = false;
            state.chain = false;
            state.config_changed = false;
            state.listener = Some(2227);
        }
        let mut multiple = ports(2227);
        multiple.listening.insert(2222);
        assert!(listener(&multiple).is_err());
        let mut status = host.status();
        status.rules.as_mut().unwrap().action = "custom".to_string();
        assert_eq!(
            availability(root, &status, &ports(2227)).await["available"],
            false
        );
        for case in ["symlink", "hardlink", "mode", "foreign"] {
            let other = root.join(case);
            write_atomic(&other, document(22), 0o600)?;
            match case {
                "symlink" => std::os::unix::fs::symlink(&other, &host.file)?,
                "hardlink" => fs::hard_link(&other, &host.file)?,
                "mode" => write_atomic(&host.file, document(22), 0o644)?,
                _ => write_atomic(&host.file, format!("{}maxretry = 6\n", document(22)), 0o600)?,
            }
            assert!(review(root).await.is_err());
            fs::remove_file(&host.file)?;
            assert_eq!(fs::read_to_string(other)?, document(22));
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn reload_failure_restores_an_absent_or_previously_managed_file() -> Result<()> {
    for previous in [None, Some(2222)] {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let host = Fixture::new(root, 22)?;
        host.state.lock().unwrap().listener = Some(2227);
        host.scope(async {
            if let Some(port) = previous {
                write_atomic(&host.file, document(port), 0o600)?;
                host.state.lock().unwrap().port = port;
            }
            let plan = review(root).await?;
            host.fail_next();
            assert!(request(root, APPLY, confirmed(&plan)).await.is_err());
            assert_eq!(existing()?, previous);
            assert_eq!(host.port(), previous.unwrap_or(22));
            assert_eq!(host.state.lock().unwrap().reloads, 2);
            assert!(absent(&root.join(PENDING)));
            assert!(request(root, APPLY, confirmed(&plan)).await.is_err());
            Ok::<_, anyhow::Error>(())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn timer_recovery_recognises_only_its_own_ticket_and_preserves_outside_changes() -> Result<()>
{
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let host = Fixture::new(root, 22)?;
    host.state.lock().unwrap().listener = Some(2227);
    host.scope(async {
        assert!(!recover(root, None, true).await?);
        let plan = review(root).await?;
        let saved = Review::load(
            root,
            text(&plan, "plan")?,
            &digest(b"\"192.0.2.1\""),
            &plan["prepared"],
        )?;
        saved.journal(root).await?;
        let marker = root.join(PENDING).join("jail-only");
        assert!(ssh_config::guard(root).is_err());
        let mut view = json!({"writable":true,"can_unban":true});
        annotate(root, &host.status(), &ports(2227), &mut view).await;
        assert_eq!(view["protection_recovery"], true);
        assert_eq!(view["protection_recovery_kind"], "standalone");
        assert_eq!(view["writable"], false);
        assert_eq!(view["can_unban"], false);
        assert_eq!(view["port_sync"]["available"], false);
        assert_eq!(view["port_sync"]["can_follow"], false);
        assert_eq!(
            view["labels"]["reason"]["key"],
            "server.ssh_jail.sync_pending"
        );
        assert_eq!(
            view["port_sync"]["labels"]["reason"],
            view["labels"]["reason"]
        );
        assert!(
            request(root, PLAN, json!({"action":"unban","ip":"192.0.2.19"}))
                .await
                .is_err()
        );
        assert!(review(root).await.is_err());
        saved.change.apply().await?;
        assert_eq!(host.port(), 2227);
        assert!(recover(root, Some(&"f".repeat(32)), false).await?);
        assert_eq!(host.port(), 2227);
        let hard = root.join("other");
        fs::hard_link(&marker, &hard)?;
        assert!(recover(root, None, true).await.is_err());
        fs::remove_file(hard)?;
        write_atomic(&marker, "f".repeat(32), 0o600)?;
        assert!(recover(root, None, true).await.is_err());
        write_atomic(&marker, &saved.ticket, 0o600)?;
        host.external_edit()?;
        assert!(recover(root, None, true).await.is_err());
        assert_eq!(fs::read_to_string(&host.file)?, "[sshd]\nport = 9999\n");
        assert_eq!(host.port(), 2227);
        assert!(marker.exists());
        write_atomic(&host.file, document(2227), 0o600)?;
        host.allowed(false);
        host.state.lock().unwrap().bans = true;
        assert!(recover(root, Some(&saved.ticket), false).await.is_err());
        assert!(host.state.lock().unwrap().bans);
        assert_eq!(host.port(), 2227);
        assert!(marker.exists());
        host.state.lock().unwrap().bans = false;
        assert!(recover(root, Some(&saved.ticket), false).await?);
        assert_eq!(host.port(), 22);
        assert!(absent(&host.file));
        assert!(absent(&root.join(PENDING)));
        assert!(!recover(root, None, true).await?);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn boot_recovery_never_starts_an_inactive_jail() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let host = Fixture::new(root, 22)?;
    host.state.lock().unwrap().listener = Some(2227);
    host.scope(async {
        let review = Review {
            ticket: Uuid::new_v4().simple().to_string(),
            prepared: now(),
            actor: String::new(),
            change: assess(&host.status(), 2227, 2227).await?,
        };
        review.journal(root).await?;
        write_atomic(&host.file, document(2227), 0o600)?;
        host.state.lock().unwrap().stopped = true;
        assert!(recover(root, None, true).await?);
        assert!(absent(&host.file));
        assert_eq!(host.state.lock().unwrap().reloads, 0);
        assert!(host.inactive());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn read_both_firewall_families_and_reject_any_preexisting_attachment() -> Result<()> {
    use std::cell::Cell;
    let mode = Cell::new("");
    let run = async |program: &str, args: &[&str]| -> Result<String> {
        match (program, args) {
            ("/usr/sbin/nft", ["list", "tables"]) => Ok(match mode.get() {
                "empty" => "",
                "parse" => "table inet f2b-table ?",
                "other" => "table ip filter",
                _ => "table inet f2b-table",
            }
            .to_string()),
            ("/usr/sbin/nft", ["list", "table", "inet", "f2b-table"]) => {
                Ok(format!("table inet f2b-table {{\n{}\n}}", mode.get()))
            }
            ("/usr/sbin/iptables-save" | "/usr/sbin/ip6tables-save", ["-t", "filter"]) => {
                if mode.get() == "missing" {
                    bail!(CONFIG)
                }
                Ok(if program == mode.get() {
                    "*filter\n:f2b-sshd - [0:0]\nCOMMIT"
                } else {
                    "*filter\n:INPUT ACCEPT [0:0]\nCOMMIT"
                }
                .to_owned())
            }
            _ => panic!("only fixed, read-only firewall queries are allowed"),
        }
    };
    for (state, ok) in [
        ("empty", true),
        ("other", true),
        ("set addr-set-sshd", false),
        ("set addr6-set-sshd", false),
        ("set addr-set-web", true),
        ("parse", false),
    ] {
        mode.set(state);
        assert_eq!(Method::Nftables.idle(&run).await.is_ok(), ok);
    }
    for (state, ok) in [
        ("clean", true),
        ("/usr/sbin/iptables-save", false),
        ("/usr/sbin/ip6tables-save", false),
        ("missing", false),
    ] {
        mode.set(state);
        assert_eq!(Method::IptablesMultiport.idle(&run).await.is_ok(), ok);
        assert_eq!(Method::IptablesMultiportV1.idle(&run).await.is_ok(), ok);
    }
    Ok(())
}

#[test]
fn unknown_action_dumps_and_ambiguous_intervals_are_read_only() {
    for (value, expected) in [
        ("'10m'", Some(600)),
        ("600", Some(600)),
        ("'15s'", Some(15)),
        ("'1h'", Some(3600)),
        ("'2d'", Some(172800)),
        ("10x", None),
        ("1h1m", None),
        ("9223372036854775807h", None),
    ] {
        assert_eq!(seconds(value), expected);
    }
    for name in ["nftables", "iptables-multiport"] {
        let method = if name == "nftables" {
            Method::Nftables
        } else {
            Method::IptablesMultiport
        };
        let rules = Rules {
            action: name.into(),
            maxretry: 5,
            findtime: 600,
            bantime: 600,
            ..Default::default()
        };
        let custom = format!(
            "['start', 'sshd']\n['set', 'sshd', 'addaction', '{name}']\n['multi-set', 'sshd', 'action', '{name}', [['port', 'ssh'], ['actionreload', 'custom']]]"
        );
        assert!(compiled(&custom, method, &rules, "ssh").is_err());
        assert!(compiled("", method, &rules, "ssh").is_err());
        assert!(!method.standard(
            "['port', 'ssh'] echo 'ssh' echo 'ssh' --dports ssh --dports ssh ",
            "ssh"
        ));
    }
}

#[test]
fn reload_will_not_switch_log_sources_or_ignore_a_late_ban() -> Result<()> {
    let files =
        "['add', 'sshd', 'auto']\n['set', 'sshd', 'addlogpath', '/var/log/auth.log', 'head']";
    let journal = "['add', 'sshd', 'systemd']\n['set', 'sshd', 'addjournalmatch', '_SYSTEMD_UNIT=sshd.service', '+', '_COMM=sshd']";
    let file_status = "|  `- File list: /var/log/auth.log";
    let journal_status = "|  `- Journal matches: _SYSTEMD_UNIT=sshd.service + _COMM=sshd";
    let updated = journal.replace("sshd.service", "ssh.service");
    let updated_status = journal_status.replace("sshd.service", "ssh.service");
    for (dump, live, other) in [
        (files, file_status, journal_status),
        (journal, journal_status, file_status),
        (journal, journal_status, updated_status.as_str()),
        (updated.as_str(), updated_status.as_str(), journal_status),
    ] {
        let dump = format!("{dump}\n['set', 'sshd', 'ignorecommand', '']");
        let status = format!("{live}\n  |- Currently banned:\t0\n");
        source_matches(&dump, &status)?;
        assert!(source_matches(&dump, &format!("{status}{other}")).is_err());
        assert!(source_matches(&dump, &status.replace(live, other)).is_err());
        assert!(source_matches(&dump, &status.replace("banned:\t0", "banned:\t1")).is_err());
        assert!(
            source_matches(
                &dump.replace("'ignorecommand', ''", "'ignorecommand', 'custom'"),
                &status
            )
            .is_err()
        );
        assert!(source_matches(&format!("{dump}\n{dump}"), &status).is_err());
    }
    Ok(())
}

#[test]
fn service_must_be_running_or_confirmed_stopped_before_recovery() -> Result<()> {
    let state = |active: &str, pid: &str| {
        service_state(&format!(
            "Id=fail2ban.service\nLoadState=loaded\nMainPID={pid}\nActiveState={active}"
        ))
    };
    assert!(state("active", "120")?);
    assert!(!state("inactive", "0")?);
    for (active, pid) in [
        ("active", "0"),
        ("inactive", "128"),
        ("activating", "0"),
        ("failed", "0"),
        ("inactive", ""),
    ] {
        assert!(state(active, pid).is_err());
    }
    assert!(service_state("LoadState=loaded\nMainPID=1\nActiveState=inactive").is_err());
    let mut observation = ports(2227);
    observation.incomplete = true;
    assert!(listener(&observation).is_err());
    Ok(())
}

#[tokio::test]
async fn original_jail_stays_intact_if_ssh_fails_first_or_already_targets_the_requested_port()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let host = Fixture::new(temp.path(), 22)?;
    host.state.lock().unwrap().listener = Some(2227);
    host.scope(async {
        let change = prepare(2227, 22).await?;
        host.state.lock().unwrap().listener = Some(22);
        change.apply().await?;
        change.verify().await?;
        change.verify_file()?;
        write_atomic(&host.file, document(22), 0o600)?;
        assert!(change.verify_file().is_err());
        fs::remove_file(&host.file)?;
        change.restore().await?;
        let next = prepare(22, 2227).await?;
        host.state.lock().unwrap().bans = true;
        host.state.lock().unwrap().chain = true;
        host.allowed(false);
        next.restore().await?;
        assert!(absent(&host.file));
        assert_eq!(host.port(), 22);
        assert_eq!(host.state.lock().unwrap().reloads, 0);
        Ok(())
    })
    .await
}
