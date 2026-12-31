//! Only temporary files and in-memory command replies. The test binary
//! cannot invoke a real SSH daemon, journal, PAM module or service manager.
use super::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

const BASE: &str = "# Site settings must survive every change.\nInclude /etc/ssh/sshd_config.d/*.conf\nUsePAM yes\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n";
const STACK: &str = "# vendor\n@include common-auth\n@include common-account\n@include common-session\n@include common-password\n";
const AUTH: &str = "auth [success=1 default=ignore] pam_unix.so nullok\nauth requisite pam_deny.so\nauth required pam_permit.so\n";
const PASSWORD: &str = "/etc/pam.d/common-auth";

#[test]
fn offer_only_ips_of_this_server_preferring_the_outbound_interface() {
    let devices = [
        json!({"ifname":"docker0","addr_info":[{"scope":"global","local":"172.17.0.1"}]}),
        json!({"ifname":"ens3","addr_info":[{"scope":"global","local":"2001:db8::2"},{"scope":"link","local":"fe80::a"},{"scope":"global","local":"127.0.0.1"},{"scope":"global","local":"not-a-domain"}]}),
        json!({"ifname":"eth0","addr_info":[{"scope":"global","local":"10.12.0.2"},{"scope":"global","local":"192.0.2.10"},{"scope":"global","local":"192.0.2.10"}]}),
    ];
    let route = Some("192.0.2.10".parse().unwrap());
    assert_eq!(
        json!(host::usable_addresses(&devices, route)),
        json!(["192.0.2.10", "10.12.0.2", "2001:db8::2"])
    );
    assert!(host::usable_addresses(&[], None).is_empty());
    assert_eq!(
        json!(host::usable_addresses(&[], route)),
        json!(["192.0.2.10"])
    );
}

#[derive(Default)]
struct Sim {
    port: u16,
    socket: bool,
    native_socket: bool,
    generated: u16,
    broken_generator: bool,
    disconnect_on_refresh: bool,
    manual_firewall: bool,
    denied: bool,
    occupied: bool,
    legacy: bool,
    sudo_removed: bool,
    no_unit: bool,
    reload_units: usize,
    no_timer: bool,
    missing_timer_reads: u8,
    missing_socket_reads: u8,
    no_reload: bool,
    drift: bool,
    bad_syntax: bool,
    broken_journal: bool,
    journal_reads: usize,
    factor_failures: Vec<anyhow::Error>,
    factor_probes: usize,
    service_down: bool,
    stopping: bool,
    disabled: bool,
    entries: Vec<Value>,
    connections: Vec<String>,
    actions: Vec<String>,
}

pub struct Fake {
    pub base: PathBuf,
    pub clock: AtomicU64,
    state: Mutex<Sim>,
}

impl Fake {
    fn new(base: &Path) -> Result<Arc<Self>> {
        let this = Arc::new(Self {
            base: base.into(),
            clock: AtomicU64::new(1_000_000),
            state: Mutex::new(Sim {
                port: 22,
                generated: 22,
                ..Default::default()
            }),
        });
        for name in [
            "etc",
            "etc/ssh",
            "etc/ssh/sshd_config.d",
            "etc/pam.d",
            "etc/systemd/system",
            "usr/lib",
            "usr/sbin",
            "proc/sys/kernel/random",
            "run",
            "executor",
        ] {
            let path = base.join(name);
            fs::create_dir_all(&path)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        }
        let arch = match std::env::consts::ARCH {
            "aarch64" => "aarch64-linux-gnu",
            _ => "x86_64-linux-gnu",
        };
        let folder = base.join(format!("usr/lib/{arch}/security"));
        fs::create_dir_all(&folder)?;
        for name in ["pam_google_authenticator.so", "pam_succeed_if.so"] {
            write_atomic(&folder.join(name), "fixture", 0o600)?;
        }
        for (file, body) in [
            ("etc/ssh/sshd_config", BASE),
            ("etc/pam.d/sshd", STACK),
            ("etc/pam.d/common-auth", AUTH),
            (
                "etc/pam.d/common-account",
                "account required pam_permit.so\n",
            ),
            ("etc/pam.d/common-session", "session required pam_unix.so\n"),
            (
                "etc/pam.d/common-password",
                "password required pam_unix.so\n",
            ),
            ("usr/lib/os-release", "ID=ubuntu\n"),
            ("usr/sbin/sshd", "fixture"),
            ("etc/machine-id", "test-machine"),
            ("proc/sys/kernel/random/boot_id", "boot-A"),
            (
                "etc/passwd",
                "root:x:0:0::/root:/bin/bash\nalice:x:1000:1000::/home/alice:/bin/bash\nbob:x:1001:1001::/home/bob:/bin/bash\neve:x:1002:1002::/home/eve:/bin/bash\n",
            ),
            (
                "etc/group",
                "root:x:0:\nsudo:x:27:alice\ndev:x:1001:bob\nguests:x:1002:eve\nops:x:1000:alice,bob\n",
            ),
        ] {
            write_atomic(&base.join(file), body, 0o644)?;
        }
        let generator = base.join("usr/lib/systemd/system-generators/sshd-socket-generator");
        fs::create_dir_all(generator.parent().unwrap())?;
        write_atomic(&generator, "fixture", 0o755)?;
        this.connect("alice", "ED25519");
        this.connect("bob", "ED25519");
        Ok(this)
    }

    fn root(&self) -> PathBuf {
        self.base.join("executor")
    }

    pub fn key(&self, name: &str) -> Vec<String> {
        vec![format!("SHA256:fixture{name}")]
    }
    pub fn firewall(&self) -> Value {
        let state = self.state.lock().unwrap();
        if state.manual_firewall {
            Value::Null
        } else if state.denied {
            json!({"decision":"deny"})
        } else {
            json!({"decision":"allow","rule":"approved"})
        }
    }
    fn connect(&self, user: &str, algorithm: &str) {
        let mut state = self.state.lock().unwrap();
        let pid = 1000 + state.entries.len();
        let peer = 35000 + pid;
        let method = match algorithm {
            "otp" => "keyboard-interactive/pam",
            "password" => "password",
            _ => "publickey",
        };
        let mut message = format!("Accepted {method} for {user} from 192.0.2.2 port {peer} ssh2");
        if method == "publickey" {
            message.push_str(&format!(": {algorithm} SHA256:fixture{user}"));
        }
        let at = self.clock.fetch_add(100, Ordering::SeqCst) + 1;
        state.entries.push(json!({"__MONOTONIC_TIMESTAMP":at.to_string(),"_UID":"0","_PID":pid.to_string(),"_EXE":"/usr/sbin/sshd","_SYSTEMD_UNIT":"ssh.service","MESSAGE":message}));
        let port = state.port;
        state.connections.push(format!(
            "ESTAB 0 0 192.0.2.1:{port} 192.0.2.2:{peer} users:((\"sshd\",pid={pid},fd=4))"
        ));
    }
    fn ssh_options(&self, file: &str, identity: Option<&str>) -> Result<String> {
        let mut source = String::new();
        for line in fs::read_to_string(file)?.lines() {
            if let Some(glob) = line.strip_prefix("Include ") {
                let folder = if glob == policy::INCLUDE {
                    self.base.join("etc/ssh/sshd_config.d")
                } else {
                    let dir = Path::new(file).parent().unwrap().join("parts");
                    ensure!(dir.starts_with(&self.base) && Path::new(glob) == dir.join("*.conf"));
                    dir
                };
                let names = fs::read_dir(folder)?
                    .map(|e| e.map(|e| e.path()))
                    .collect::<std::io::Result<BTreeSet<_>>>()?;
                for name in names {
                    if name.extension().is_some_and(|ext| ext == "conf") {
                        source.push_str(&fs::read_to_string(name)?);
                        source.push('\n');
                    }
                }
            } else {
                source.push_str(line);
                source.push('\n');
            }
        }
        let mut defaults = BTreeMap::from([
            ("port".to_owned(), "22".to_owned()),
            ("pubkeyauthentication".into(), "yes".into()),
            ("passwordauthentication".into(), "yes".into()),
            ("permitrootlogin".into(), "without-password".into()),
            ("strictmodes".into(), "yes".into()),
            ("permitemptypasswords".into(), "no".into()),
            ("authenticationmethods".into(), "any".into()),
            ("authorizedkeyscommand".into(), "none".into()),
            (
                "authorizedkeysfile".into(),
                ".ssh/authorized_keys .ssh/authorized_keys2".into(),
            ),
            ("trustedusercakeys".into(), "none".into()),
            ("chrootdirectory".into(), "none".into()),
            ("forcecommand".into(), "none".into()),
            ("usepam".into(), "no".into()),
            ("kbdinteractiveauthentication".into(), "yes".into()),
            (
                "pubkeyacceptedalgorithms".into(),
                "ssh-ed25519,sk-ssh-ed25519@openssh.com,sk-ecdsa-sha2-nistp256@openssh.com".into(),
            ),
        ]);
        let mut global = BTreeMap::new();
        let mut rules = BTreeMap::new();
        let mut which = None;
        for line in source
            .lines()
            .map(str::trim)
            .filter(|s| !s.starts_with('#') && !s.is_empty())
        {
            if let Some(name) = line.strip_prefix("Match User ") {
                which = Some(name);
                continue;
            }
            let Some((name, value)) = line.split_once(' ') else {
                continue;
            };
            let key = name.to_ascii_lowercase();
            let value = value.split('#').next().unwrap().trim().trim_matches('"');
            if which.is_none() {
                if key != "include" {
                    global.entry(key).or_insert(value.to_owned());
                }
            } else if which == identity {
                rules.entry(key).or_insert(value.to_owned());
            }
        }
        defaults.extend(global);
        defaults.extend(rules);
        Ok(defaults
            .into_iter()
            .map(|(k, v)| format!("{k} {v}\n"))
            .collect())
    }

    pub fn invoke(&self, binary: &str, args: &[&str]) -> Result<String> {
        let mut state = self.state.lock().unwrap();
        if binary == host::RUN
            && (args.contains(&"/usr/bin/stat") || args.contains(&"/usr/bin/grep"))
        {
            assert!(args.contains(&"--property=RuntimeMaxSec=5s"));
            assert!(args.contains(&"--property=ProtectHome=read-only"));
            state.factor_probes += 1;
            if let Some(error) = state.factor_failures.pop() {
                return Err(error);
            }
        }
        match (binary,args) {
            ("/usr/sbin/sshd",["-V"])=>Ok(if state.legacy {"sshd: illegal option -- V\nOpenSSH_8.9p1 Ubuntu"} else {"OpenSSH_9.6p1"}.into()),
            ("/usr/sbin/sshd",["-t","-f",file])=>{
                ensure!(Path::new(file).starts_with(&self.base),"outside fixture");
                ensure!(!state.service_down || self.base.join("run/sshd").is_dir(),"missing runtime directory");
                ensure!(!(state.bad_syntax&&file.contains("ssh-check-")),"invalid candidate");
                Ok(String::new())
            },
            ("/usr/sbin/sshd",["-T","-f",file,rest @ ..])=>{
                let name=rest.get(1).and_then(|s|s.strip_prefix("user=")).and_then(|s|s.split_once(',')).map(|(n,_)|n);
                let mut value=self.ssh_options(file,name)?;
                if state.drift && file.contains("ssh-check-") && name==Some("bob") {value=value.replace("pubkeyauthentication yes","pubkeyauthentication no");}
                Ok(value)
            },
            (host::CTL,["show",..,"ssh.socket"]) if state.missing_socket_reads>0=>{
                state.missing_socket_reads-=1;
                bail!("socket state unavailable");
            }
            (host::CTL,["show",..,"ssh.socket"]) if state.native_socket=>{
                let port=state.generated;
                Ok(format!("Id=ssh.socket\nLoadState=loaded\nActiveState=active\nUnitFileState=enabled\nNeedDaemonReload=no\nTriggers=ssh.service\nAccept=no\nFragmentPath=/usr/lib/systemd/system/ssh.socket\nDropInPaths=/run/systemd/generator/ssh.socket.d/addresses.conf\nListen=0.0.0.0:{port} (Stream)\nListen=[::]:{port} (Stream)\n"))
            },
            (host::CTL,["show",..,"ssh.socket"])=>Ok(if state.socket {"LoadState=loaded\nActiveState=active\nUnitFileState=enabled"}else{"LoadState=loaded\nActiveState=inactive\nUnitFileState=disabled"}.into()),
            (host::CTL,["show","--no-pager","--property=Id,LoadState,ActiveState,MainPID","--","ssh.service"])=>{
                let state=if state.stopping{"deactivating\nMainPID=101"}else if state.service_down{"inactive\nMainPID=0"}else{"active\nMainPID=101"};
                Ok(format!("Id=ssh.service\nLoadState=loaded\nActiveState={state}\n"))
            },
            (host::CTL,["show",..,"ssh.service"])=>{
                ensure!(!state.service_down,"not running");
                Ok("LoadState=loaded\nId=ssh.service\nActiveState=active\nMainPID=101\nCanReload=yes\nNeedDaemonReload=no\nKillMode=process\nRequires=ssh.socket\nFragmentPath=/usr/lib/systemd/system/ssh.service\nDropInPaths=\nExecStart={ path=/usr/sbin/sshd ; argv[]=/usr/sbin/sshd -D $SSHD_OPTS ; }\n".into())
            },
            (host::CTL,["show",..,"arivo-ssh-config-recover.service"])=>Ok("LoadState=loaded\nUnitFileState=enabled\nNeedDaemonReload=no\nFragmentPath=/etc/systemd/system/arivo-ssh-config-recover.service\n".into()),
            (host::CTL,["is-active",_]) if state.missing_timer_reads>0=>{
                state.missing_timer_reads-=1;
                bail!("timer state unavailable");
            }
            (host::CTL,["is-active",timer]) if timer.ends_with(".timer")=>Ok(if state.no_timer {"inactive"}else{"active"}.into()),
            (host::CTL,["reload","ssh.service"])=>{
                ensure!(!state.service_down,"not running");
                state.actions.push("reload".into());
                if std::mem::take(&mut state.no_reload) {bail!("reload failure")}
                let raw=self.ssh_options(self.base.join("etc/ssh/sshd_config").to_str().unwrap(),None)?;
                state.port=raw.lines().find_map(|s|s.strip_prefix("port ")).unwrap().parse()?;
                Ok(String::new())
            }
            (host::CTL,["restart","ssh.socket"]|["restart","ssh.socket","ssh.service"]) if state.native_socket=>{
                ensure!(state.service_down == (args.len() == 2));
                state.actions.push("restart".into());
                if std::mem::take(&mut state.no_reload) {bail!("restart failure")}
                state.port=state.generated;
                Ok(String::new())
            },
            (host::CTL,["daemon-reload"])=>{
                state.reload_units+=1;
                ensure!(!state.no_unit,"no systemd reload");
                if state.disconnect_on_refresh { state.connections.clear(); }
                if state.native_socket && !state.broken_generator {
                    let raw=self.ssh_options(self.base.join("etc/ssh/sshd_config").to_str().unwrap(),None)?;
                    state.generated=raw.lines().find_map(|s|s.strip_prefix("port ")).unwrap().parse()?;
                }
                Ok(String::new())
            },
            (host::CTL,["--no-reload","enable","arivo-ssh-config-recover.service"]|["stop","--no-block",_])=>Ok(String::new()),
            (host::RUN,["--quiet","--collect","--no-ask-password","--on-active=180s",..])=>{
                state.actions.push("arm".into());
                Ok(String::new())
            },
            (host::RUN,_) if args.contains(&"/usr/bin/stat")=>{
                let uid=args.iter().find_map(|s|s.strip_prefix("--uid=")).unwrap();
                Ok(format!("{uid}:400:1:149:8100"))
            },
            (host::RUN,_) if args.contains(&"/usr/bin/grep")=>{
                ensure!(!state.disabled,"missing TOTP");
                Ok(String::new())
            },
            ("/usr/bin/passwd",["-S","--",name])=>Ok(format!("{name} P 01/01/2026 0 90 14 -1")),
            ("/usr/bin/sudo",["-n","-l","-U","alice"])=>Ok(if state.sudo_removed {"not available"} else {"(ALL : ALL) ALL"}.into()),
            ("/usr/bin/ss",["-H","-tnp"])=>Ok(state.connections.join("\n")),
            ("/usr/bin/ss",["-H","-ltnp"]) if state.native_socket=>{
                let port = state.port;
                let daemon = if state.service_down {""} else {"(\"sshd\",pid=101,fd=3),"};
                Ok(format!("LISTEN 0 128 0.0.0.0:{port} 0.0.0.0:* users:({daemon}(\"systemd\",pid=1,fd=4))\nLISTEN 0 128 [::]:{port} [::]:* users:({daemon}(\"systemd\",pid=1,fd=5))\n"))
            },
            ("/usr/bin/ss",["-H","-ltnp"])=>Ok(format!("LISTEN 0 128 0.0.0.0:{} 0.0.0.0:* users:((\"sshd\",pid=101,fd=3))\n{}",state.port,if state.occupied {"LISTEN 0 20 0.0.0.0:2244 0.0.0.0:*"}else{""})),
            ("/usr/bin/journalctl",_)=>{
                state.journal_reads+=1;
                ensure!(!state.broken_journal,"journal missing");
                Ok(state.entries.iter().map(Value::to_string).collect::<Vec<_>>().join("\n"))
            },
            _=>bail!("Unexpected fixture command: {binary}"),
        }
    }
}

async fn context(test: impl AsyncFn(Arc<Fake>) -> Result<()>) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let fake = Fake::new(dir.path())?;
    TEST_HOST.scope(fake.clone(), test(fake)).await
}

async fn apply(fake: &Fake, mut request: Value, mfa: bool) -> Result<Value> {
    let base = if mfa { "ssh-mfa" } else { "ssh-config" };
    let review = executor(&fake.root(), &format!("{base}-plan"), &request).await?;
    request["confirm"] = json!(true);
    if review["port_change"].is_object() {
        request["verified_network"] = json!(true);
    }
    request["plan"] = review["plan"].clone();
    executor(&fake.root(), &format!("{base}-apply"), &request).await
}

#[test]
fn supports_checked_openssh_versions_on_debian_and_ubuntu() {
    for version in [
        "OpenSSH_8.9p1 Ubuntu",
        "OpenSSH_9.6p1",
        "OpenSSH_10.0p1",
        "sshd: illegal option -- V\nOpenSSH_8.9p1",
    ] {
        assert!(host::openssh_version(version).is_some_and(|v| v >= (8, 9)));
    }
    for version in ["OpenSSH_8.8p1", "OpenSSH_7.9", "OpenSSH_9.X", "unknown"] {
        assert!(!host::openssh_version(version).is_some_and(|v| v >= (8, 9)));
    }
}

#[tokio::test]
async fn verified_root_can_edit_without_sudo_but_cannot_lock_itself_out() -> Result<()> {
    context(async |fake| {
        let root = &fake.root();
        let main = host::path(host::MAIN);
        fs::write(
            host::path("/etc/passwd"),
            "root:x:0:0::/root:/bin/bash\nbob:x:1001:1001::/home/bob:/bin/bash\n",
        )?;
        let body = format!("AuthenticationMethods publickey\n{BASE}");
        fs::write(&main, &body)?;
        let input = json!({"verify_user":"root","changes":{"managed_keys":true}});
        let status = async || executor(root, "ssh-config", &json!({})).await;
        assert!(executor(root, "ssh-config-plan", &input).await.is_err());
        fake.state.lock().unwrap().broken_journal = true;
        let unverified = status().await?;
        assert_eq!(unverified["editable"], false);
        assert_eq!(unverified["can_draft"], true);
        assert!(executor(root, "ssh-config-plan", &input).await.is_err());
        fake.state.lock().unwrap().broken_journal = false;
        fake.connect("root", "otp");
        assert_ne!(status().await?["prepare_root"], true);
        fake.connect("root", "ED25519");
        for value in ["no", "forced-commands-only"] {
            fs::write(&main, format!("PermitRootLogin {value}\n{body}"))?;
            assert_ne!(status().await?["prepare_root"], true);
            assert!(executor(root, "ssh-config-plan", &input).await.is_err());
        }
        fs::write(&main, &body)?;
        fake.state.lock().unwrap().legacy = true;
        let old = status().await?;
        assert_eq!(old["editable"], true);
        assert_eq!(old["timed_keys"], false);
        assert_eq!(old["prepare_root"], false);
        assert!(executor(root, "ssh-config-plan", &input).await.is_err());
        let ordinary = json!({"verify_user":"root","changes":{"deny_users":["bob"]}});
        assert!(executor(root, "ssh-config-plan", &ordinary).await.is_ok());
        fake.state.lock().unwrap().legacy = false;
        let ready = status().await?;
        assert_eq!(ready["prepare_root"], true, "{ready}");
        assert_eq!(ready["editable"], true);
        assert_eq!(ready["root_admin"], true);
        assert_eq!(ready["can_draft"], true);
        for changes in [
            json!({"root":"no"}),
            json!({"deny_users":["root"]}),
            json!({"allow_users":["bob"]}),
            json!({"deny_groups":["root"]}),
            json!({"managed_keys":true,"port":22}),
            json!({"managed_keys":true,"allow_users":["root"]}),
            json!({"managed_keys":true,"password":false}),
        ] {
            let denied = json!({"verify_user":"root","changes":changes});
            assert!(executor(root, "ssh-config-plan", &denied).await.is_err());
        }
        assert!(
            executor(
                root,
                "ssh-mfa-plan",
                &json!({"verify_user":"root","user":"bob","method":"totp"})
            )
            .await
            .is_err()
        );
        let first = apply(&fake, input.clone(), false).await?;
        let ticket = first["pending"]["ticket"].as_str().unwrap();
        assert_eq!(first["pending"]["verified"], false);
        assert_eq!(first["pending"]["verify_user"], "root");
        fake.clock.fetch_add(181_000_000, Ordering::SeqCst);
        recover(root, Some(ticket), false).await?;
        assert_eq!(fs::read_to_string(&main)?, body);
        let trial = apply(&fake, input.clone(), false).await?;
        let confirm = json!({"ticket":trial["pending"]["ticket"],"confirm":true});
        assert!(
            executor(root, "ssh-config-confirm", &confirm)
                .await
                .is_err()
        );
        fake.connect("bob", "ED25519");
        assert!(
            executor(root, "ssh-config-confirm", &confirm)
                .await
                .is_err()
        );
        fake.connect("root", "ED25519");
        let done = executor(root, "ssh-config-confirm", &confirm).await?;
        assert_eq!(done["editable"], true);
        assert_eq!(done["prepare_root"], false);
        assert_eq!(done["settings"]["managed_keys"], true);
        assert_eq!(done["settings"]["root"], "prohibit-password");
        assert_eq!(done["settings"]["key_only"], true);
        assert!(fs::read_to_string(&main)?.ends_with(&body));
        let edit = json!({"verify_user":"root","changes":{"deny_users":["bob"]}});
        let applied = apply(&fake, edit, false).await?;
        assert_eq!(applied["settings"]["deny_users"], json!(["bob"]));
        let confirmation = json!({"ticket":applied["pending"]["ticket"],"confirm":true});
        assert!(
            executor(root, "ssh-config-confirm", &confirmation)
                .await
                .is_err()
        );
        fake.connect("root", "ED25519");
        assert_eq!(
            executor(root, "ssh-config-confirm", &confirmation).await?["last"]["state"],
            "confirmed"
        );
        assert_eq!(fs::read_to_string(host::path(host::PAM))?, STACK);
        assert!(executor(root, "ssh-config-plan", &input).await.is_err());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn key_only_source_is_never_replaced_by_an_implicit_password_change() -> Result<()> {
    context(async |fake| {
        let root = &fake.root();
        let main = host::path(host::MAIN);
        let body = format!("AuthenticationMethods publickey\nPasswordAuthentication yes\n{BASE}");
        fs::write(&main, &body)?;
        let current = executor(root, "ssh-config", &json!({})).await?;
        assert_eq!(current["editable"], true, "{current}");
        assert_eq!(current["settings"]["key_only"], true);
        assert_eq!(current["settings"]["password"], false);
        assert!(
            current["users"]
                .as_array()
                .unwrap()
                .iter()
                .all(|u| u["password"] == false)
        );
        for changes in [
            json!({"password":true}),
            json!({"password_users":{"bob":true}}),
        ] {
            let request = json!({"verify_user":"alice","changes":changes});
            assert!(executor(root, "ssh-config-plan", &request).await.is_err());
        }
        let factor = json!({"user":"bob","verify_user":"alice","method":"totp"});
        assert!(executor(root, "ssh-mfa-plan", &factor).await.is_err());
        let request = json!({"verify_user":"alice","changes":{"managed_keys":true}});
        let trial = apply(&fake, request, false).await?;
        let proposed = fs::read_to_string(&main)?;
        assert!(proposed.ends_with(&body));
        assert_eq!(proposed.matches("AuthenticationMethods").count(), 1);
        assert_eq!(trial["settings"]["managed_keys"], true);
        assert_eq!(trial["settings"]["key_only"], true);
        assert_eq!(fs::read_to_string(host::path(host::PAM))?, STACK);
        executor(
            root,
            "ssh-config-revert",
            &json!({"ticket":trial["pending"]["ticket"]}),
        )
        .await?;
        assert_eq!(fs::read_to_string(main)?, body);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn custom_methods_report_verified_directives_without_exposing_files_or_allowing_changes()
-> Result<()> {
    context(async |fake| {
        let root=&fake.root();
        let main=host::path(host::MAIN);
        let original=format!("Port 2233\nAuthenticationMethods publickey,keyboard-interactive:pam\nKbdInteractiveAuthentication yes\nBanner /private/admin-banner\n{BASE}");
        fs::write(&main, &original)?;
        let state=executor(root,"ssh-config",&json!({})).await?;
        assert_eq!(state["editable"],false);
        assert!(state["settings"].is_null());
        assert_eq!(state["observed"]["ports"],json!([2233]));
        assert_eq!(state["observed"]["methods"],"publickey,keyboard-interactive:pam");
        assert_eq!(state["observed"]["interactive"],true);
        assert_eq!(state["observed"]["publickey"],true);
        assert_eq!(state["observed"]["root"],"prohibit-password");
        assert!(!state.to_string().contains("admin-banner"));
        assert!(state["reason"].as_str().unwrap().contains("AuthenticationMethods"));
        let request=json!({"verify_user":"alice","changes":{"managed_keys":true}});
        assert!(executor(root,"ssh-config-plan",&request).await.is_err());
        assert_eq!(fs::read_to_string(&main)?,original);
        assert!(fake.state.lock().unwrap().actions.is_empty());
        fs::write(&main, format!("Include /tmp/unknown/*\n{original}"))?;
        let unsafe_source=executor(root,"ssh-config",&json!({})).await?;
        assert!(unsafe_source["observed"].is_null());
        assert_eq!(unsafe_source["editable"],false);
        Ok(())
    }).await
}

#[tokio::test]
async fn manual_rollback_checks_the_saved_ssh_overlay_without_changing_it() -> Result<()> {
    context(async |fake| {
        let path = host::path(host::MAIN);
        let old = "0.18.1-rc.2";
        for policy in [
            json!({"password": true}),
            json!({"publickey": false}),
            json!({"publickey": true}),
            json!({"key_only": false, "password": true}),
        ] {
            let overlay: Overlay = serde_json::from_value(json!({"policy":policy,"paths":[]}))?;
            let config = overlay.render(&format!("Port 2205\n{BASE}"))?;
            fs::write(&path, &config)?;
            assert_eq!(rollback_compatible(old), policy == json!({"password":true}));
            assert!(rollback_compatible("0.19.0-rc.1"));
            assert_eq!(fs::read_to_string(&path)?, config);
        }
        fs::write(&path, format!("Port 2205\n{BASE}"))?;
        assert!(rollback_compatible(old));
        fs::remove_file(&path)?;
        assert!(rollback_compatible(old));
        assert!(!path.exists());
        assert!(fake.state.lock().unwrap().actions.is_empty());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn password_and_key_switches_need_their_own_confirmed_working_login() -> Result<()> {
    context(async |fake| {
        let root = &fake.root();
        let path = host::path(host::MAIN);
        let source =
            format!("AuthenticationMethods publickey\nKbdInteractiveAuthentication yes\n{BASE}");
        fs::write(&path, &source)?;
        let plan = async |user: &str, changes: Value| {
            executor(
                root,
                "ssh-config-plan",
                &json!({"verify_user":user,"changes":changes}),
            )
            .await
        };
        for changes in [
            json!({"key_only":false}),
            json!({"publickey":false}),
            json!({"password":true}),
            json!({"key_only":true,"password":true}),
        ] {
            assert!(plan("alice", changes).await.is_err());
        }
        let allow = json!({"verify_user":"alice","changes":{"password":true,"key_only":false}});
        let staged = apply(&fake, allow, false).await?;
        assert_eq!(staged["settings"]["password"], true);
        assert_eq!(staged["settings"]["key_only"], false);
        assert_eq!(staged["settings"]["publickey"], true);
        assert!(!staged["pending"]["verify_password"].as_bool().unwrap());
        let next = fs::read_to_string(&path)?;
        assert!(next.ends_with(&source));
        for line in [
            "AuthenticationMethods any",
            "KbdInteractiveAuthentication no",
            "GSSAPIAuthentication no",
            "HostbasedAuthentication no",
        ] {
            assert!(next.contains(line));
        }
        let confirm = json!({"ticket":staged["pending"]["ticket"],"confirm":true});
        fake.connect("alice", "ED25519");
        executor(root, "ssh-config-confirm", &confirm).await?;
        assert!(!rollback_compatible("0.18.1-rc.2"));
        let off = json!({"publickey":false});
        assert!(plan("alice", off.clone()).await.is_err());
        fake.connect("bob", "password");
        fake.connect("root", "ED25519");
        fake.connect("root", "password");
        fake.connect("alice", "otp");
        assert!(plan("bob", off.clone()).await.is_err());
        assert!(plan("root", off.clone()).await.is_err());
        assert!(plan("alice", off.clone()).await.is_err());
        fake.connect("alice", "password");
        let preview = plan("alice", off.clone()).await?;
        let warnings = preview["labels"]["warnings"].as_array().unwrap();
        let index = warnings
            .iter()
            .position(|value| value["key"] == "server.ssh_policy.affected")
            .unwrap();
        assert_eq!(warnings[index]["args"]["affected"], 1);
        let line = Text::from_server(&warnings[index]).unwrap();
        assert_eq!(preview["warnings"][index], line.english());
        assert!(line.english().contains("lose SSH access"));
        assert!(
            plan("alice", json!({"publickey":false,"port":2661}))
                .await
                .is_err()
        );
        let staged = apply(&fake, json!({"verify_user":"alice","changes":off}), false).await?;
        assert!(
            staged["settings"]["publickey"] == false
                && staged["pending"]["verify_password"] == true
        );
        assert!(!staged.to_string().contains("SHA256:"));
        let confirm = json!({"ticket":staged["pending"]["ticket"],"confirm":true});
        assert!(
            executor(root, "ssh-config-confirm", &confirm)
                .await
                .is_err()
        );
        fake.connect("alice", "ED25519");
        fake.connect("bob", "password");
        assert!(
            executor(root, "ssh-config-confirm", &confirm)
                .await
                .is_err()
        );
        fake.connect("alice", "password");
        fake.state.lock().unwrap().sudo_removed = true;
        assert!(
            executor(root, "ssh-config-confirm", &confirm)
                .await
                .is_err()
        );
        fake.state.lock().unwrap().sudo_removed = false;
        let done = executor(root, "ssh-config-confirm", &confirm).await?;
        assert!(done["editable"] == true && done["root_admin"] == false);
        assert!(plan("alice", json!({"password":false})).await.is_err());
        assert!(
            plan("alice", json!({"password_users":{"alice":false}}))
                .await
                .is_err()
        );
        assert!(plan("alice", json!({"managed_keys":true})).await.is_err());
        assert!(!rollback_compatible("0.18.1-rc.2"));
        let only_password = fs::read_to_string(&path)?;
        let on = json!({"verify_user":"alice","changes":{"publickey":true}});
        let trial = apply(&fake, on.clone(), false).await?;
        fake.clock.fetch_add(181_000_000, Ordering::SeqCst);
        recover(root, trial["pending"]["ticket"].as_str(), false).await?;
        assert_eq!(fs::read_to_string(&path)?, only_password);
        let trial = apply(&fake, on, false).await?;
        assert_eq!(trial["pending"]["verify_password"], true);
        fake.connect("alice", "password");
        executor(
            root,
            "ssh-config-confirm",
            &json!({"ticket":trial["pending"]["ticket"],"confirm":true}),
        )
        .await?;
        fake.connect("alice", "ED25519");
        let trial = apply(
            &fake,
            json!({"verify_user":"alice","changes":{"password":false}}),
            false,
        )
        .await?;
        let restore = json!({"ticket":trial["pending"]["ticket"],"confirm":true});
        fake.connect("alice", "password");
        assert!(
            executor(root, "ssh-config-confirm", &restore)
                .await
                .is_err()
        );
        fake.connect("alice", "ED25519");
        let result = executor(root, "ssh-config-confirm", &restore).await?;
        assert!(result["settings"]["password"] == false && result["settings"]["publickey"] == true);
        assert!(!rollback_compatible("0.18.1-rc.2"));
        assert!(rollback_compatible("0.19.0-rc.1"));
        Ok(())
    })
    .await
}

#[tokio::test]
async fn toggling_password_does_not_open_root_or_replace_custom_authentication() -> Result<()> {
    context(async |fake| {
        let root = &fake.root();
        let main = host::path(host::MAIN);
        fake.connect("root", "ED25519");
        let change = json!({"verify_user":"root","changes":{"password":true,"key_only":false}});
        for methods in [
            "publickey,password",
            "publickey,keyboard-interactive:pam",
            "publickey",
        ] {
            let raw = format!("AuthenticationMethods {methods}\nPermitRootLogin yes\n{BASE}");
            fs::write(&main, &raw)?;
            assert!(executor(root, "ssh-config-plan", &change).await.is_err());
            assert_eq!(fs::read_to_string(&main)?, raw);
        }
        let mut safer = change;
        safer["changes"]["root"] = json!("prohibit-password");
        let review = executor(root, "ssh-config-plan", &safer).await?;
        assert!(
            review["after"]["password"] == true && review["after"]["root"] == "prohibit-password"
        );
        assert_eq!(review["verify_password"], false);
        fs::write(
            &main,
            format!("PermitRootLogin yes\nPasswordAuthentication yes\n{BASE}"),
        )?;
        let extend = json!({"verify_user":"alice","changes":{"allow_users":["alice","root"]}});
        assert!(executor(root, "ssh-config-plan", &extend).await.is_err());
        Ok(())
    })
    .await
}

#[test]
fn long_ssh_access_lists_keep_all_targets_in_the_localized_review() {
    let names = (0..128)
        .map(|i| format!("{}-{i:03}", "a".repeat(60)))
        .collect::<Vec<_>>();
    let mut changes = Vec::new();
    policy::access_list(Msg("server.ssh_policy.deny_users"), &names, &mut changes);
    assert!(changes.len() > 1);
    for (tag, heading) in [
        ("en", "Denied users"),
        ("de", "Gesperrte Benutzer"),
        ("ru", "Запрещённые пользователи"),
    ] {
        let language = crate::language::resolve("panel", tag);
        let rows = changes
            .iter()
            .map(|message| Text::from_server(&json!(message)).unwrap().render(language))
            .collect::<Vec<_>>();
        assert!(rows.iter().all(|text| text.starts_with(heading)));
        let all = rows.join("\n");
        for name in &names {
            assert_eq!(all.matches(name).count(), 1);
        }
    }
}

#[tokio::test]
async fn display_language_preserves_ssh_trial_identity_and_missing_labels_cannot_block_recovery()
-> Result<()> {
    context(async |fake| {
        let root = &fake.root();
        let request = json!({"verify_user":"alice","changes":{"managed_keys":true}});
        let plan = executor(root, "ssh-config-plan", &request).await?;
        let mut submit = request;
        submit["plan"] = plan["plan"].clone();
        submit["confirm"] = json!(true);
        for (tag, action, warning) in [
            ("en", "separate source", "180 seconds"),
            ("de", "separate Quelle", "180 Sekunden"),
            ("ru", "отдельный источник", "180 секунд"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let mut display = plan.clone();
                    crate::ssh_admin::present("ssh-config-plan", &mut display);
                    assert!(display["changes"][0].as_str().unwrap().contains(action));
                    assert!(display["warnings"][1].as_str().unwrap().contains(warning));
                    for key in [
                        "plan",
                        "prepared",
                        "expires",
                        "before",
                        "after",
                        "verify_user",
                        "verify_password",
                        "port_change",
                    ] {
                        assert_eq!(display[key], plan[key]);
                    }
                })
                .await;
        }
        let staged = crate::language::resolve("panel", "de")
            .scope(executor(root, "ssh-config-apply", &submit))
            .await?;
        let ticket = staged["pending"]["ticket"].as_str().unwrap();
        let journal = root.join(PENDING).join("state.json");
        let original = fs::read(&journal)?;
        let stored: Value = serde_json::from_slice(&original)?;
        assert!(stored.get("labels").is_none());
        let meta = root.join("ssh-config-caption.json");
        assert_eq!(meta.metadata()?.permissions().mode() & 0o777, 0o600);
        let mut view = executor(root, "ssh-config", &json!({})).await?;
        assert_eq!(
            view["pending"]["labels"]["summary"],
            plan["labels"]["summary"]
        );
        crate::language::resolve("panel", "ru")
            .scope(async {
                crate::ssh_admin::present("ssh-config", &mut view);
                assert!(
                    view["pending"]["summary"]
                        .as_str()
                        .unwrap()
                        .contains("отдельный источник")
                );
                assert!(
                    view["pending"]["reason"]
                        .as_str()
                        .unwrap()
                        .contains("alice")
                );
                assert_eq!(view["pending"]["ticket"], ticket);
                assert_eq!(view["pending"]["verified"], false);
            })
            .await;
        for data in [
            json!({"ticket":"another","summary":plan["labels"]["summary"]}).to_string(),
            "broken".into(),
        ] {
            fs::write(&meta, data)?;
            let mut view = executor(root, "ssh-config", &json!({})).await?;
            crate::ssh_admin::present("ssh-config", &mut view);
            assert_eq!(
                view["pending"]["labels"]["summary"]["key"],
                "server.detail.original"
            );
            assert_eq!(view["pending"]["ticket"], ticket);
            assert_eq!(fs::read(&journal)?, original);
            assert!(
                executor(
                    root,
                    "ssh-config-confirm",
                    &json!({"ticket":ticket,"confirm":true})
                )
                .await
                .is_err()
            );
        }
        fs::remove_file(meta)?;
        recover(root, Some(ticket), true).await?;
        assert!(!journal.exists());
        assert_eq!(fs::read_to_string(host::path(host::MAIN))?, BASE);
        assert_eq!(
            fake.state.lock().unwrap().actions,
            ["arm", "reload", "reload"]
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn source_password_root_policy_filters_and_explicit_new_connection() -> Result<()> {
    context(async |fake|{
        let root=&fake.root();
        let status=executor(root,"ssh-config",&json!({})).await?;
        assert!(status["editable"]==true,"{status}");
        let request=json!({"verify_user":"alice","changes":{"managed_keys":true,"password":true,"root":"no",
            "password_users":{"bob":false},"allow_groups":["ops"],"deny_users":["eve"]}});
        let reads=fake.state.lock().unwrap().journal_reads;
        let staged=apply(&fake,request,false).await?;
        // Plan, pre-apply inspection and post-reload verification. The
        // response must not spend the SSH trial window on a fourth pass.
        assert_eq!(fake.state.lock().unwrap().journal_reads,reads+3);
        assert_eq!(staged["settings"]["managed_keys"],true);
        assert!(staged["pending"]["verified"]==false && !staged.to_string().contains("SHA256:"));
        assert!(guard(root).is_err());
        let ticket=&staged["pending"]["ticket"];
        let confirm=json!({"ticket":ticket,"confirm":true});
        assert!(executor(root,"ssh-config-confirm",&confirm).await.is_err());
        assert_eq!(fake.state.lock().unwrap().journal_reads,reads+4);
        fake.connect("bob","ED25519");
        assert!(executor(root,"ssh-config-confirm",&confirm).await.is_err());
        fake.connect("alice","ED25519");
        let done=executor(root,"ssh-config-confirm",&confirm).await?;
        assert_eq!(done["last"]["state"],"confirmed");
        assert_eq!(done["last"]["labels"]["summary"],staged["pending"]["labels"]["summary"]);
        let summary=Text::from_server(&done["last"]["labels"]["summary"]).unwrap();
        for tag in ["en","ru","de"] {
            let text=summary.render(crate::language::resolve("panel",tag));
            assert!(text.contains("eve")&&text.contains("ops")&&text.contains("bob")&&!text.contains("L-"),"{text}");
        }
        assert!(!root.join("ssh-config-caption.json").exists());
        assert!(done["pending"].is_null() && guard(root).is_ok());
        let raw=fs::read_to_string(host::path(host::MAIN))?;
        assert!(raw.contains(BASE) && raw.contains("AuthorizedKeysFile .ssh/authorized_keys .ssh/authorized_keys2 /etc/ssh/arivo-keys/%u-%U"));
        assert_eq!(fake.state.lock().unwrap().actions,["arm","reload"]);
        assert_eq!(fake.state.lock().unwrap().reload_units,1);
        Ok(())
    }).await
}

#[tokio::test]
async fn failed_checks_cannot_modify_files_and_failed_reload_rolls_back() -> Result<()> {
    context(async |fake| {
        let root = fake.root();
        let input = json!({"verify_user":"alice","changes":{"root":"no","port":2244}});
        for bad in [
            json!({"deny_groups":["ops"]}),
            json!({"allow_users":["bob"]}),
            json!({"allow_users":["*"]}),
            json!({"root":"yes"}),
            json!({"port":8731}),
            json!({"password_users":{"root":true}}),
            json!({"permit":true}),
        ] {
            assert!(
                executor(
                    &root,
                    "ssh-config-plan",
                    &json!({"verify_user":"alice","changes":bad})
                )
                .await
                .is_err()
            );
        }
        for flag in ["socket", "occupied", "denied", "drift", "syntax", "journal"] {
            {
                let mut s = fake.state.lock().unwrap();
                s.socket = flag == "socket";
                s.occupied = flag == "occupied";
                s.denied = flag == "denied";
                s.drift = flag == "drift";
                s.bad_syntax = flag == "syntax";
                s.broken_journal = flag == "journal";
            }
            assert!(
                executor(&root, "ssh-config-plan", &input).await.is_err(),
                "{flag}"
            );
            assert_eq!(fs::read_to_string(host::path(host::MAIN))?, BASE);
        }
        fake.state.lock().unwrap().broken_journal = false;
        fake.state.lock().unwrap().no_unit = true;
        let failure = apply(&fake, input.clone(), false).await.unwrap_err();
        assert!(failure.to_string().contains("systemd"));
        assert!(fake.state.lock().unwrap().actions.is_empty());
        assert_eq!(fs::read_to_string(host::path(host::MAIN))?, BASE);
        fake.state.lock().unwrap().no_unit = false;
        fake.state.lock().unwrap().no_timer = true;
        assert!(apply(&fake, input.clone(), false).await.is_err());
        assert_eq!(fs::read_to_string(host::path(host::MAIN))?, BASE);
        fake.state.lock().unwrap().no_timer = false;
        fake.state.lock().unwrap().no_reload = true;
        assert!(apply(&fake, input.clone(), false).await.is_err());
        assert_eq!(fs::read_to_string(host::path(host::MAIN))?, BASE);
        assert!(guard(&root).is_ok());
        let trial = apply(&fake, input, false).await?;
        assert_eq!(trial["settings"]["port"], 2244);
        recover(&root, Some("incorrect"), false).await?;
        assert!(guard(&root).is_err());
        fake.clock.fetch_add(181_000_000, Ordering::SeqCst);
        let token = &trial["pending"]["ticket"];
        assert!(
            executor(
                &root,
                "ssh-config-confirm",
                &json!({"ticket":token,"confirm":true})
            )
            .await
            .is_err()
        );
        recover(&root, token.as_str(), false).await?;
        assert_eq!(fake.state.lock().unwrap().port, 22);
        assert_eq!(recovery::last(&root)["state"], "expired");
        assert_eq!(fs::read_to_string(host::path(host::MAIN))?, BASE);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn factor_preparation_only_retries_a_timed_out_read_once() -> Result<()> {
    async fn elapsed() -> anyhow::Error {
        let timeout = tokio::time::timeout(std::time::Duration::ZERO, std::future::pending::<()>())
            .await
            .unwrap_err();
        Msg("server.ops.timeout").because(timeout)
    }
    context(async |fake| {
        let snapshot = inspect(&fake.root(), false).await?;
        let user = snapshot.account("bob")?;
        let failure = elapsed().await;
        fake.state.lock().unwrap().factor_failures.push(failure);
        mfa::prepared(user).await?;
        assert_eq!(fake.state.lock().unwrap().factor_probes, 3);
        let failures = vec![elapsed().await, elapsed().await];
        fake.state.lock().unwrap().factor_failures = failures;
        assert!(mfa::prepared(user).await.is_err());
        assert_eq!(fake.state.lock().unwrap().factor_probes, 5);
        // Similar words or a file check that actually failed are final.
        fake.state
            .lock()
            .unwrap()
            .factor_failures
            .push(Msg("server.ops.timeout").into());
        assert!(mfa::prepared(user).await.is_err());
        assert_eq!(fake.state.lock().unwrap().factor_probes, 6);
        fake.state.lock().unwrap().disabled = true;
        assert!(mfa::prepared(user).await.is_err());
        let state = fake.state.lock().unwrap();
        assert_eq!(state.factor_probes, 8);
        assert!(state.actions.is_empty());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn otp_enrollment_is_scoped_and_needs_two_fresh_connections_even_to_turn_off() -> Result<()> {
    context(async |fake| {
        let root = &fake.root();
        let request = json!({"verify_user":"alice","user":"bob","method":"totp"});
        fake.state.lock().unwrap().disabled = true;
        assert!(executor(root, "ssh-mfa-plan", &request).await.is_err());
        fake.state.lock().unwrap().disabled = false;
        for key in ["secret", "otp", "password", "auth_code"] {
            let mut bad = request.clone();
            bad[key] = json!("DO-NOT-STORE");
            assert!(executor(root, "ssh-mfa-plan", &bad).await.is_err());
        }
        let trial = apply(&fake, request, true).await?;
        let file = fs::read_to_string(host::path(host::PAM))?;
        assert!(file.contains("auth [success=1 auth_err=ignore ignore=ignore default=die] pam_succeed_if.so quiet user != bob\nauth required pam_google_authenticator.so\n"));
        assert!(
            file.starts_with(STACK)
                && file.contains("quiet user != bob")
                && file.contains("auth required pam_google_authenticator.so")
                && !file.contains("nullok")
        );
        assert!(!trial.to_string().contains("DO-NOT-STORE"));
        let approval = json!({"ticket":trial["pending"]["ticket"],"confirm":true});
        assert!(
            executor(root, "ssh-config-confirm", &approval)
                .await
                .is_err()
        );
        fake.connect("alice", "ED25519");
        fake.connect("bob", "ED25519");
        let view = executor(root, "ssh-config", &json!({})).await?;
        assert_eq!(view["pending"]["backup_verified"], true);
        assert_eq!(view["pending"]["factor_verified"], false);
        assert!(executor(root, "ssh-mfa-confirm", &approval).await.is_err());
        fake.connect("bob", "otp");
        let done = executor(root, "ssh-mfa-confirm", &approval).await?;
        assert_eq!(done["last"]["state"], "confirmed");
        assert_eq!(done["users"][1]["mfa"], "totp");
        let independent = json!({"verify_user":"alice","changes":{"root":"no","password":true}});
        let next = apply(&fake, independent, false).await?;
        assert_eq!(next["users"][1]["password"], false);
        assert_eq!(fs::read_to_string(host::path(host::PAM))?, file);
        let invalid = json!({"verify_user":"alice","changes":{"password_users":{"bob":true}}});
        executor(
            root,
            "ssh-config-revert",
            &json!({"ticket":next["pending"]["ticket"]}),
        )
        .await?;
        assert!(executor(root, "ssh-config-plan", &invalid).await.is_err());
        let off = json!({"verify_user":"alice","user":"bob","method":"off"});
        let withdrawal = apply(&fake, off.clone(), true).await?;
        assert_eq!(fs::read_to_string(host::path(host::PAM))?, STACK);
        let confirm = json!({"ticket":withdrawal["pending"]["ticket"],"confirm":true});
        assert!(executor(root, "ssh-mfa-confirm", &confirm).await.is_err());
        executor(root, "ssh-mfa-revert", &json!({"ticket":confirm["ticket"]})).await?;
        assert_eq!(fs::read_to_string(host::path(host::PAM))?, file);
        let withdrawal = apply(&fake, off, true).await?;
        fake.connect("alice", "ED25519");
        fake.connect("bob", "ED25519");
        executor(
            root,
            "ssh-mfa-confirm",
            &json!({"ticket":withdrawal["pending"]["ticket"],"confirm":true}),
        )
        .await?;
        assert_eq!(fs::read_to_string(host::path(host::MAIN))?, BASE);
        assert_eq!(fs::read_to_string(host::path(host::PAM))?, STACK);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn hardware_security_key_and_boot_rollback_never_modify_unmanaged_pam() -> Result<()> {
    context(async |fake| {
        let root = &fake.root();
        let raw = BASE.replace("UsePAM yes", "UsePAM no");
        fs::write(host::path(host::MAIN), &raw)?;
        let request = json!({"verify_user":"alice","user":"bob","method":"security-key"});
        assert!(executor(root, "ssh-mfa-plan", &request).await.is_err());
        fake.connect("bob", "ED25519-SK");
        let trial = apply(&fake, request, true).await?;
        assert_eq!(trial["totp_available"], false);
        assert!(
            fs::read_to_string(host::path(host::MAIN))?
                .contains("PubkeyAuthOptions verify-required")
        );
        let approval = json!({"ticket":trial["pending"]["ticket"],"confirm":true});
        fake.connect("bob", "ED25519");
        fake.connect("alice", "ED25519");
        assert!(executor(root, "ssh-mfa-confirm", &approval).await.is_err());
        fake.connect("bob", "ED25519-SK");
        assert_eq!(
            executor(root, "ssh-config", &json!({})).await?["pending"]["verified"],
            true
        );
        fake.state.lock().unwrap().service_down = true;
        recover(root, None, true).await?;
        assert_eq!(fs::read_to_string(host::path(host::MAIN))?, raw);
        assert_eq!(fs::read_to_string(host::path(host::PAM))?, STACK);
        assert_eq!(recovery::last(root)["state"], "expired");
        assert!(guard(root).is_ok());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn stale_plans_edited_files_insecure_sources_and_nonstandard_factors_are_refused()
-> Result<()> {
    context(async |fake| {
        let root = &fake.root();
        let request = json!({"verify_user":"alice","changes":{"managed_keys":true}});
        let mut body = request.clone();
        let origin = executor(root, "ssh-config-plan", &request).await?;
        body["plan"] = origin["plan"].clone();
        body["confirm"] = json!(true);
        fake.clock.fetch_add(601_000_000, Ordering::SeqCst);
        assert!(executor(root, "ssh-config-apply", &body).await.is_err());
        let fresh = executor(root, "ssh-config-plan", &request).await?;
        body["plan"] = fresh["plan"].clone();
        let include = host::path("/etc/ssh/sshd_config.d/site.conf");
        write_atomic(&include, "# Changed by owner\n", 0o600)?;
        assert!(executor(root, "ssh-config-apply", &body).await.is_err());
        fs::remove_file(include)?;
        let machine = host::path("/etc/machine-id");
        fs::write(&machine, "new-machine")?;
        assert!(executor(root, "ssh-config-apply", &body).await.is_err());
        fs::write(&machine, "test-machine")?;
        let main = host::path(host::MAIN);
        for extra in [
            "Match User eve\n    PasswordAuthentication yes",
            "AllowUsers alice",
            "Include /tmp/unknown/*",
            "AuthenticationMethods publickey,password",
        ] {
            fs::write(&main, format!("{BASE}\n{extra}\n"))?;
            assert_eq!(
                executor(root, "ssh-config", &json!({})).await?["editable"],
                false
            );
            assert!(executor(root, "ssh-config-plan", &request).await.is_err());
        }
        fs::write(&main, BASE)?;
        fs::write(
            host::path(PASSWORD),
            format!("{AUTH}\nauth required pam_external.so\n"),
        )?;
        assert!(executor(root, "ssh-config-plan", &request).await.is_err());
        fs::write(host::path(PASSWORD), AUTH)?;
        let directory = host::path("/etc/ssh/arivo-keys");
        fs::create_dir(&directory)?;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        fs::write(directory.join("old-grant"), "old")?;
        assert!(executor(root, "ssh-config-plan", &request).await.is_err());
        fs::remove_file(directory.join("old-grant"))?;
        let trial = apply(&fake, request, false).await?;
        let approved = fs::read_to_string(&main)?;
        let changed = format!("{approved}\n# External change\n");
        fs::write(&main, &changed)?;
        fake.connect("alice", "ED25519");
        assert!(
            executor(
                root,
                "ssh-config-confirm",
                &json!({"confirm":true,"ticket":trial["pending"]["ticket"]})
            )
            .await
            .is_err()
        );
        assert!(recover(root, None, true).await.is_err());
        assert_eq!(fs::read_to_string(&main)?, changed);
        fs::write(&main, approved)?;
        recover(root, None, true).await?;
        assert_eq!(fs::read_to_string(main)?, BASE);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn timed_out_otp_trial_restores_ssh_and_pam_with_service_stopped_and_run_dir_missing()
-> Result<()> {
    context(async |fake| {
        let root = &fake.root();
        let request = json!({"verify_user":"alice","user":"bob","method":"totp"});
        let trial = apply(&fake, request, true).await?;
        let ticket = trial["pending"]["ticket"].as_str();
        let pam = host::path(host::PAM);
        let ssh = host::path(host::MAIN);
        assert!(fs::read_to_string(&pam)?.contains("pam_google_authenticator.so"));
        assert!(guard_linux(&json!({"action":"user-delete","name":"bob"})).is_err());
        {
            let mut state = fake.state.lock().unwrap();
            state.service_down = true;
            state.stopping = true;
        }
        fake.clock.fetch_add(181_000_000, Ordering::SeqCst);
        assert!(recover(root, ticket, false).await.is_err());
        assert!(guard(root).is_err());
        assert!(fs::read_to_string(&pam)?.contains("pam_google_authenticator.so"));
        assert!(!host::path("/run/sshd").exists());
        fake.state.lock().unwrap().stopping = false;
        recover(root, ticket, false).await?;
        assert_eq!(fs::read_to_string(ssh)?, BASE);
        assert_eq!(fs::read_to_string(&pam)?, STACK);
        assert!(guard(root).is_ok() && host::path("/run/sshd").is_dir());
        let reply = executor(root, "ssh-config", &json!({})).await?;
        assert_eq!(reply["last"]["service"], "inactive");
        assert_eq!(reply["last"]["state"], "expired");
        assert!(
            reply["last"]["notice"]
                .as_str()
                .unwrap()
                .contains("did not start it")
        );
        assert!(reply["pending"].is_null() && reply["editable"] == false);
        recover(root, ticket, false).await?;
        assert_eq!(fake.state.lock().unwrap().actions, ["arm", "reload"]);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn linux_deletion_rename_and_shell_changes_preserve_approved_ssh_principals() -> Result<()> {
    context(async |fake| {
        let drop_group = json!({"action":"group-delete","name":"guests"});
        guard_linux(&drop_group)?;
        let trial = apply(
            &fake,
            json!({"verify_user":"alice","changes":{"deny_groups":["guests"],
            "allow_groups":["ops"],"deny_users":["eve"],"password_users":{"bob":true}}}),
            false,
        )
        .await?;
        fake.connect("alice", "ED25519");
        executor(
            &fake.root(),
            "ssh-config-confirm",
            &json!({"ticket":trial["pending"]["ticket"],"confirm":true}),
        )
        .await?;
        let file = host::path(host::MAIN);
        let expected = fs::read(&file)?;
        let _hold = runtime::lock(&fake.root())?;
        assert!(guard_group_reuse("guests").is_err());
        assert!(guard_group_reuse("ops").is_err());
        guard_group_reuse("other")?;
        let included = host::path("/etc/ssh/sshd_config.d/site.conf");
        for rule in [
            "AllowGroups ops other",
            "DenyGroups oth*",
            "Match Group other\n    PasswordAuthentication yes",
        ] {
            fs::write(&included, rule)?;
            assert!(guard_group_reuse("other").is_err());
        }
        fs::write(
            &included,
            "DenyGroups guests\nAuthenticationMethods publickey,password",
        )?;
        guard_group_reuse("other")?;
        for blocked in [
            drop_group,
            json!({"action":"group-rename","name":"ops","next_name":"operators"}),
            json!({"action":"user-edit","name":"bob","login":false}),
            json!({"action":"user-delete","name":"eve"}),
        ] {
            assert!(
                guard_linux(&blocked)
                    .unwrap_err()
                    .to_string()
                    .contains("SSH")
            );
        }
        for allowed in [
            json!({"action":"user-edit","name":"bob","login":true}),
            json!({"action":"user-delete","name":"other"}),
            json!({"action":"group-delete","name":"other"}),
        ] {
            guard_linux(&allowed)?;
        }
        assert_eq!(expected, fs::read(file)?);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn single_site_port_preserves_source_and_needs_network_review_and_fresh_login() -> Result<()>
{
    for included in [false, true] {
        context(async |fake| {
            let root = fake.root();
            let file = host::path(host::MAIN);
            let name = "10-site.conf";
            let path = if included {
                port::path(name)?
            } else {
                file.clone()
            };
            let original = format!(
                "# site\n  PoRt  \"22\"  # unchanged\r\n{}",
                if included { "" } else { BASE }
            );
            write_atomic(&path, &original, 0o600)?;
            fake.state.lock().unwrap().manual_firewall = true;
            let source = if included {
                format!("/etc/ssh/sshd_config.d/{name}")
            } else {
                host::MAIN.into()
            };
            let view = executor(&root, "ssh-config", &json!({})).await?;
            assert_eq!(view["port_source"], source);
            let mut input = json!({"verify_user":"alice","changes":{"port":2244}});
            let plan = executor(&root, "ssh-config-plan", &input).await?;
            assert_eq!(
                plan["port_change"],
                json!({"source":source,"port":2244,"socket":false,"manual_firewall":true})
            );
            input["plan"] = plan["plan"].clone();
            input["confirm"] = json!(true);
            let failure = executor(&root, "ssh-config-apply", &input)
                .await
                .unwrap_err();
            for (tag, warning) in [
                ("en", "recovery console"),
                ("ru", "консоли восстановления"),
                ("de", "Wiederherstellungskonsole"),
            ] {
                let shown = crate::language::resolve("panel", tag)
                    .scope(async { failure.to_string() })
                    .await;
                assert!(shown.contains(warning));
            }
            assert!(fake.state.lock().unwrap().actions.is_empty());
            input["verified_network"] = json!(true);
            fake.state.lock().unwrap().manual_firewall = false;
            assert!(executor(&root, "ssh-config-apply", &input).await.is_err());
            assert_eq!(fs::read_to_string(&path)?, original);
            fake.state.lock().unwrap().manual_firewall = true;
            let result = executor(&root, "ssh-config-apply", &input).await?;
            let proof = json!({"confirm":true,"ticket":result["pending"]["ticket"]});
            assert_eq!(result["pending"]["verified"], false);
            assert_eq!(result["settings"]["port"], 2244);
            assert_eq!(host::read(&path)?.mode, 0o600);
            assert_eq!(
                fs::read_to_string(&path)?,
                original.replace("\"22\"", "\"2244\"")
            );
            if included {
                assert_eq!(fs::read_to_string(&file)?, BASE);
            }
            assert!(executor(&root, "ssh-config-confirm", &proof).await.is_err());
            fake.connect("alice", "ED25519");
            let done = executor(&root, "ssh-config-confirm", &proof).await?;
            assert_eq!(done["last"]["state"], "confirmed");
            assert_eq!(done["settings"]["port"], 2244);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn transient_status_reads_never_replay_arm_or_restart_and_permanent_failure_refuses_writes()
-> Result<()> {
    for failures in [1, 2] {
        context(async |fake| {
            assert!(
                host::system_status(&["restart", "ssh.socket", "ssh.service"])
                    .await
                    .is_err()
            );
            let root = fake.root();
            let input = json!({"verify_user":"alice","changes":{"port":2244}});
            {
                let mut state = fake.state.lock().unwrap();
                state.native_socket = true;
                state.missing_socket_reads = 1;
                state.missing_timer_reads = failures;
            }
            let result = apply(&fake, input, false).await;
            if failures == 1 {
                let trial = result?;
                assert_eq!(trial["pending"]["verified"], false);
                assert_eq!(fake.state.lock().unwrap().actions, ["arm", "restart"]);
                recover(&root, trial["pending"]["ticket"].as_str(), false).await?;
            } else {
                assert!(result.unwrap_err().to_string().contains("rollback timer"));
                assert_eq!(fake.state.lock().unwrap().actions, ["arm"]);
            }
            assert!(guard(&root).is_ok());
            assert_eq!(fs::read_to_string(host::path(host::MAIN))?, BASE);
            Ok(())
        })
        .await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_disconnected_control_session_or_stale_socket_stops_before_arming() -> Result<()> {
    context(async |fake| {
        let root = fake.root();
        fake.state.lock().unwrap().native_socket = true;
        let service = host::service().await?;
        let socket = service.activation.unwrap();
        let actual = host::run("/usr/bin/ss", &["-H", "-ltnp"], 5, 8192).await?;
        socket.bound(&actual, Some(101))?;
        for invalid in [
            actual.lines().next().unwrap().to_string(),
            actual.replace("pid=101,", "pid=1011,"),
            actual.replace("pid=1,", "pid=11,"),
            actual.replace("[::]:22", "[::1]:22"),
            actual.replace(":22 ", ":23 "),
        ] {
            assert!(socket.bound(&invalid, Some(101)).is_err());
        }
        fake.state.lock().unwrap().disconnect_on_refresh = true;
        let input = json!({"verify_user":"alice","changes":{"port":2244}});
        let error = apply(&fake, input, false).await.unwrap_err();
        assert!(error.to_string().contains("verification session closed"));
        assert!(guard(&root).is_ok());
        assert!(fake.state.lock().unwrap().actions.is_empty());
        assert_eq!(fs::read_to_string(host::path(host::MAIN))?, BASE);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn generated_socket_rolls_back_a_failed_restart_and_restores_an_idle_listener() -> Result<()>
{
    context(async |fake| {
        let root = fake.root();
        let fragment = port::path("00-host.conf")?;
        write_atomic(&fragment, "Port 22\n", 0o600)?;
        fake.state.lock().unwrap().native_socket = true;
        let input = json!({"verify_user":"alice","changes":{"port":2244}});
        let plan = executor(&root, "ssh-config-plan", &input).await?;
        assert_eq!(plan["port_change"]["socket"], true);
        fake.state.lock().unwrap().no_reload = true;
        assert!(apply(&fake, input.clone(), false).await.is_err());
        assert_eq!(recovery::last(&root)["state"], "reverted");
        assert_eq!(
            fake.state.lock().unwrap().actions,
            ["arm", "restart", "restart"]
        );
        assert_eq!(fs::read_to_string(&fragment)?, "Port 22\n");
        fake.state.lock().unwrap().broken_generator = true;
        assert!(apply(&fake, input.clone(), false).await.is_err());
        assert_eq!(fs::read_to_string(&fragment)?, "Port 22\n");
        fake.state.lock().unwrap().broken_generator = false;
        let result = apply(&fake, input, false).await?;
        assert_eq!(result["settings"]["port"], 2244);
        assert_eq!(fs::read_to_string(&fragment)?, "Port 2244\n");
        assert_eq!(fs::read_to_string(host::path(host::MAIN))?, BASE);
        fake.state.lock().unwrap().service_down = true;
        fake.clock.fetch_add(181_000_000, Ordering::SeqCst);
        recover(&root, result["pending"]["ticket"].as_str(), false).await?;
        assert_eq!(fs::read_to_string(&fragment)?, "Port 22\n");
        assert_eq!(fake.state.lock().unwrap().port, 22);
        assert!(fake.state.lock().unwrap().service_down);
        assert_eq!(recovery::last(&root)["state"], "expired");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn port_review_rejects_ambiguous_sources_and_never_overwrites_a_new_fragment() -> Result<()> {
    context(async |fake| {
        let root = fake.root();
        let input = json!({"verify_user":"alice","changes":{"port":2244}});
        for invalid in [
            ".foo.conf",
            "../bar.conf",
            "foo/1.conf",
            "name.cfg",
            "bad\nname.conf",
        ] {
            assert!(port::path(invalid).is_err());
        }
        let fragment = port::path("site.conf")?;
        for body in [
            "Port 22\nPort 22\n",
            "Port xx\n",
            "ListenAddress 0.0.0.0\n",
            "Port 022\n",
        ] {
            write_atomic(&fragment, body, 0o600)?;
            assert!(
                executor(&root, "ssh-config-plan", &input).await.is_err(),
                "{body}"
            );
            assert_eq!(fs::read_to_string(&fragment)?, body);
        }
        write_atomic(&fragment, "Port 22\n", 0o600)?;
        let plan = executor(&root, "ssh-config-plan", &input).await?;
        let mut request = input.clone();
        request["confirm"] = json!(true);
        request["verified_network"] = json!(true);
        request["plan"] = plan["plan"].clone();
        write_atomic(&fragment, "Port 22\n# changed\n", 0o600)?;
        assert!(executor(&root, "ssh-config-apply", &request).await.is_err());
        assert!(fake.state.lock().unwrap().actions.is_empty());
        let result = apply(&fake, input, false).await?;
        let ticket = result["pending"]["ticket"].as_str();
        write_atomic(&fragment, "Port 2244\n# local edit\n", 0o600)?;
        assert!(recover(&root, ticket, false).await.is_err());
        assert_eq!(fs::read_to_string(&fragment)?, "Port 2244\n# local edit\n");
        assert!(guard(&root).is_err());
        write_atomic(&fragment, "Port 2244\n# changed\n", 0o600)?;
        recover(&root, ticket, false).await?;
        assert_eq!(fs::read_to_string(&fragment)?, "Port 22\n# changed\n");
        assert!(guard(&root).is_ok());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn reject_port_growth_past_the_file_read_limit_before_creating_a_plan() -> Result<()> {
    for included in [false, true] {
        context(async |fake| {
            let path = if included {
                port::path("site.conf")?
            } else {
                host::path(host::MAIN)
            };
            let mut original = String::from("Port 22\n");
            if !included {
                original.push_str(BASE);
            }
            let limit = 256 * 1024;
            while original.len() + 81 < limit {
                original.push_str(&format!("#{}\n", ".".repeat(79)));
            }
            original.push_str(&"#".repeat(limit - original.len()));
            assert_eq!(original.len(), limit);
            write_atomic(&path, &original, 0o600)?;
            let request = json!({"verify_user":"alice","changes":{"port":2244}});
            let view = executor(&fake.root(), "ssh-config", &json!({})).await?;
            assert_eq!(view["port_editable"], true);
            let error = executor(&fake.root(), "ssh-config-plan", &request)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("too large"), "{error}");
            assert!(fake.state.lock().unwrap().actions.is_empty());
            assert_eq!(fs::read_to_string(path)?, original);
            Ok(())
        })
        .await?;
    }
    Ok(())
}
