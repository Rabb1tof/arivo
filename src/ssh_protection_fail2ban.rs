//! Fail2ban only. Read the daemon's effective state, never edit a user's
//! jail files or execute administrator-provided commands from those files.
use super::*;
use std::os::unix::fs::MetadataExt;

const CLIENT: &str = "/usr/bin/fail2ban-client";
const UNKNOWN: &str = "Не удалось безопасно распознать правила sshd. Доступна только диагностика";
const CUSTOM: &str = "Действие sshd отличается от стандартного правила nftables или iptables для одного TCP-порта. Проверьте действия и порты в настройках Fail2ban на сервере.";
const LIST: &str = "Не удалось получить полный список блокировок. Проверьте fail2ban-client get sshd banip на сервере.";
const NO_TIMES: &str = "Список адресов получен без подтверждения сроков. Проверьте поддержку fail2ban-client get sshd banip --with-time.";
const PARAMETERS: &str = "Не удалось проверить число попыток и интервалы sshd. Сверьте maxretry, findtime и bantime на сервере.";
const UNCERTAIN: &str =
    "Fail2ban не подтвердил изменение. Обновите список и проверьте службу перед повтором";

#[derive(Serialize, Clone, PartialEq, Eq)]
struct Ban {
    ip: IpAddr,
    since: Option<String>,
    seconds: Option<i64>,
    until: Option<String>,
}

#[derive(Serialize, Default, Clone, PartialEq, Eq)]
struct Rules {
    maxretry: i64,
    findtime: i64,
    bantime: i64,
    ignored: Vec<String>,
    action: String,
    port: u16,
}

#[derive(Serialize, Default)]
struct Status {
    installed: bool,
    running: bool,
    jails: Vec<String>,
    jails_known: bool,
    rules: Option<Rules>,
    observed: Value,
    blocked: Vec<Ban>,
    blocked_known: bool,
    writable: bool,
    reason: String,
}

async fn run_command(binary: &str, args: &[&str]) -> Result<String> {
    Ok(
        String::from_utf8(output(program(binary).args(args), 5, 1024 * 1024).await?)?
            .trim()
            .to_owned(),
    )
}

fn active_jails(raw: &str) -> Result<Vec<String>> {
    let list = raw
        .lines()
        .find_map(|s| s.split_once("Jail list:").map(|(_, list)| list.trim()))
        .context(UNKNOWN)?;
    let names = list
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    ensure!(
        names.len() <= 256
            && names.iter().all(|s| s.len() <= 80
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))),
        UNKNOWN
    );
    Ok(names)
}

fn parse_ip(raw: &str) -> Result<IpAddr> {
    let ip = raw.parse::<IpAddr>().context("Проверьте IP-адрес")?;
    ensure!(
        ip == ip.to_canonical() && !ip.is_unspecified() && !ip.is_multicast(),
        "Укажите отдельный IPv4 или IPv6"
    );
    Ok(ip)
}

fn parse_time(day: &str, time: &str) -> Result<String> {
    let value = format!("{day} {time}");
    ensure!(
        value.len() == 19
            && value
                .bytes()
                .zip(b"0000-00-00 00:00:00")
                .all(|(c, slot)| if *slot == b'0' {
                    c.is_ascii_digit()
                } else {
                    c == *slot
                }),
        UNKNOWN
    );
    Ok(value)
}

fn bans(raw: &str) -> Result<Vec<Ban>> {
    let mut list = BTreeMap::new();
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        let parts = line.split_ascii_whitespace().collect::<Vec<_>>();
        let [ip, date, start, "+", duration, "=", until, end] = parts.as_slice() else {
            bail!(UNKNOWN)
        };
        let ip = parse_ip(ip)?;
        let seconds = duration.parse::<i64>().context(UNKNOWN)?;
        let row = Ban {
            ip,
            since: Some(parse_time(date, start)?),
            seconds: Some(seconds),
            until: if seconds < 0 {
                None
            } else {
                Some(parse_time(until, end)?)
            },
        };
        ensure!(list.len() < 1024 && list.insert(ip, row).is_none(), UNKNOWN);
    }
    Ok(list.into_values().collect())
}

// Older clients can return the addresses without timestamps. This is a
// complete list only if every entry was understood. It never allows writes.
fn addresses(raw: &str) -> Result<Vec<Ban>> {
    let mut seen = BTreeSet::new();
    raw.split_ascii_whitespace()
        .map(|value| {
            let ip = parse_ip(value)?;
            ensure!(seen.len() < 1024 && seen.insert(ip), LIST);
            Ok(Ban {
                ip,
                since: None,
                seconds: None,
                until: None,
            })
        })
        .collect()
}

fn network(raw: &str) -> Result<(IpAddr, u32)> {
    let (address, len) = raw
        .split_once('/')
        .map_or((raw, None), |(a, b)| (a, Some(b)));
    let ip = address.parse::<IpAddr>().context(UNKNOWN)?;
    ensure!(ip.to_canonical() == ip, UNKNOWN);
    let (bits, zero) = match ip {
        IpAddr::V4(v) => (32, u32::from(v).trailing_zeros()),
        IpAddr::V6(v) => (128, u128::from(v).trailing_zeros()),
    };
    let prefix = len.map(str::parse::<u32>).transpose()?.unwrap_or(bits);
    ensure!(
        (1..=bits).contains(&prefix) && zero >= bits - prefix,
        UNKNOWN
    );
    Ok((ip, bits - prefix))
}

fn covered(list: &[String], addr: IpAddr) -> Result<bool> {
    for range in list {
        let (ip, shift) = network(range)?;
        let covers = match (ip, addr) {
            (IpAddr::V4(a), IpAddr::V4(b)) => u32::from(a) >> shift == u32::from(b) >> shift,
            (IpAddr::V6(a), IpAddr::V6(b)) => u128::from(a) >> shift == u128::from(b) >> shift,
            _ => false,
        };
        if covers {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ignore_list(raw: &str) -> Result<Vec<String>> {
    if raw == "No IP address/network is ignored" {
        return Ok(Vec::new());
    }
    let mut lines = raw.lines();
    ensure!(
        lines.next() == Some("These IP addresses/networks are ignored:"),
        UNKNOWN
    );
    let mut values = BTreeSet::new();
    for line in lines {
        let item = line
            .strip_prefix("|- ")
            .or_else(|| line.strip_prefix("`- "))
            .context(UNKNOWN)?
            .trim();
        network(item)?;
        ensure!(values.len() < 256, UNKNOWN);
        values.insert(item.to_owned());
    }
    ensure!(!values.is_empty(), UNKNOWN);
    Ok(values.into_iter().collect())
}

// On Debian/Ubuntu the current default is named "nftables". The *same*
// action name, port, actionban and actionunban can also cover every port.
// Compare the daemon's expanded templates as inert text, never run them.
const NFT_START: &str = r"nft add table inet f2b-table
nft -- add chain inet f2b-table f2b-chain \{ type filter hook input priority -1 \; \}
nft add set inet f2b-table <addr_set> \{ type <addr_type>\; \}
for proto in $(echo 'tcp' | sed 's/,/ /g'); do
nft add rule inet f2b-table f2b-chain $proto dport \{ $(echo '<port>' | sed s/:/-/g) \} <addr_family> saddr @<addr_set> reject
done";
const NFT_CHECK: &str = r"nft list chain inet f2b-table f2b-chain | grep -q '@<addr_set>[ \t]'";
const IPT_START: &str = r"{ <iptables> -C f2b-sshd -j RETURN >/dev/null 2>&1; } || { <iptables> -N f2b-sshd || true; <iptables> -A f2b-sshd -j RETURN; }
for proto in $(echo 'tcp' | sed 's/,/ /g'); do
{ <iptables> -C INPUT -p $proto <ports> -j f2b-sshd >/dev/null 2>&1; } || { <iptables> -I INPUT -p $proto <ports> -j f2b-sshd; }
done";
const IPT_CHECK: &str = r"for proto in $(echo 'tcp' | sed 's/,/ /g'); do
<iptables> -C INPUT -p $proto <ports> -j f2b-sshd
done";

fn standard_scope(action: &str, port: &str, start: &str, check: &str) -> bool {
    match action {
        "nftables" | "nftables-multiport" => {
            start == NFT_START.replace("<port>", port) && check == NFT_CHECK
        }
        "iptables" | "iptables-multiport" => {
            ["--dport", "-m multiport --dports"].iter().any(|flag| {
                let ports = format!("{flag} {port}");
                start == IPT_START.replace("<ports>", &ports)
                    && check == IPT_CHECK.replace("<ports>", &ports)
            })
        }
        _ => false,
    }
}

fn action_name(raw: &str) -> Option<&str> {
    let names = raw
        .strip_prefix("The jail sshd has the following actions:")?
        .trim();
    (names.len() <= 80
        && !names.is_empty()
        && names
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
    .then_some(names)
}

async fn read_rules(
    run: &impl AsyncFn(&[&str]) -> Result<String>,
    status: &mut Status,
) -> Result<()> {
    let get = async |field: &str| run(&["get", "sshd", field]).await;
    let number = async |field: &str| get(field).await.ok()?.trim().parse::<i64>().ok();
    let maxretry = number("maxretry").await;
    let findtime = number("findtime").await;
    let bantime = number("bantime").await;
    let ignored = get("ignoreip")
        .await
        .ok()
        .and_then(|v| ignore_list(&v).ok());
    let actions = get("actions").await.ok();
    let action = actions.as_deref().and_then(action_name);
    status.observed = json!({"maxretry":maxretry,"findtime":findtime,"bantime":bantime,
        "ignored":ignored,"action":action});
    let rules = Rules {
        maxretry:maxretry.context(PARAMETERS)?,
        findtime:findtime.context(PARAMETERS)?,
        bantime:bantime.context(PARAMETERS)?,
        ignored:ignored.context("Не удалось подтвердить доверенные сети. Проверьте ignoreip в правиле sshd. Нужны IP-адреса или подсети CIDR.")?,
        action:action.unwrap_or_default().into(),
        ..Default::default()
    };
    status.rules = Some(rules);
    let Some(action) = action else {
        bail!(
            "Нужно ровно одно стандартное действие. Сверьте список через fail2ban-client get sshd actions."
        );
    };
    let (ban, unban) = match action {
        "iptables" | "iptables-multiport" => (
            "<iptables> -I f2b-sshd 1 -s <ip> -j <blocktype>",
            "<iptables> -D f2b-sshd -s <ip> -j <blocktype>",
        ),
        "nftables" | "nftables-multiport" => (
            r"nft add element inet f2b-table <addr_set> \{ <ip> \}",
            r"nft delete element inet f2b-table <addr_set> \{ <ip> \}",
        ),
        _ => bail!(CUSTOM),
    };
    // Only the four fixed action names above may reach the client.
    let attr = async |key: &str| {
        run(&["get", "sshd", "action", action, key])
            .await
            .context(CUSTOM)
    };
    let raw = attr("port").await?;
    let port = if raw == "ssh" {
        22
    } else {
        raw.parse::<u16>()
            .ok()
            .filter(|n| *n > 0 && n.to_string() == raw)
            .context(
                "Правило sshd должно защищать один порт SSH. Сверьте параметр port на сервере.",
            )?
    };
    let rules = status.rules.as_mut().context(UNKNOWN)?;
    ensure!(
        attr("protocol").await? == "tcp" && attr("name").await? == "sshd",
        CUSTOM
    );
    ensure!(
        attr("actionban").await? == ban
            && attr("actionunban").await? == unban
            && standard_scope(
                action,
                &raw,
                &attr("actionstart").await?,
                &attr("actioncheck").await?
            ),
        CUSTOM
    );
    // The port property alone is not evidence that the action uses it.
    rules.port = port;
    ensure!(
        rules.maxretry > 0 && rules.findtime > 0 && rules.bantime > 0,
        "Для изменения через панель нужны положительные значения maxretry, findtime и конечный срок bantime."
    );
    let incremental = get("bantime.increment").await.ok();
    ensure!(
        matches!(
            incremental.as_deref(),
            Some("False" | "false" | "None" | "" | "0")
        ),
        "Не подтверждён постоянный срок блокировки. Сверьте параметр bantime.increment на сервере."
    );
    Ok(())
}

async fn inspect(installed: bool, run: &impl AsyncFn(&[&str]) -> Result<String>) -> Status {
    let mut status = Status {
        installed,
        ..Default::default()
    };
    if !installed {
        status.reason = "Fail2ban не установлен".into();
        return status;
    }
    let Ok(overall) = run(&["status"]).await else {
        status.reason = "Служба не отвечает. Проверьте конфигурацию и запуск Fail2ban".into();
        return status;
    };
    status.running = true;
    let Ok(jails) = active_jails(&overall) else {
        status.reason =
            "Не удалось получить список правил. Проверьте fail2ban-client status на сервере."
                .into();
        return status;
    };
    status.jails = jails;
    status.jails_known = true;
    if !status.jails.iter().any(|name| name == "sshd") {
        status.reason =
            "Правило sshd не активно. Сначала проверьте настройки Fail2ban на сервере".into();
        return status;
    }
    let timed = run(&["get", "sshd", "banip", "--with-time"])
        .await
        .and_then(|s| bans(&s));
    let times_known = timed.is_ok();
    let blocked = match timed {
        Ok(rows) => Ok(rows),
        Err(_) => run(&["get", "sshd", "banip"])
            .await
            .and_then(|s| addresses(&s)),
    };
    status.blocked_known = blocked.is_ok();
    status.blocked = blocked.unwrap_or_default();
    let mut reasons = Vec::new();
    if let Err(error) = read_rules(run, &mut status).await {
        reasons.push(error.to_string());
    }
    if !times_known {
        reasons.push(if status.blocked_known { NO_TIMES } else { LIST }.into());
    }
    status.writable = reasons.is_empty();
    status.reason = reasons.join(" ");
    status
}

fn ssh_peers(raw: &str, port: u16) -> Result<BTreeSet<IpAddr>> {
    let mut peers = BTreeSet::new();
    for row in raw.lines().filter(|l| !l.trim().is_empty()) {
        let mut fields = row.split_ascii_whitespace().rev();
        let peer = fields
            .next()
            .and_then(|v| v.rsplit_once(':'))
            .context(UNKNOWN)?
            .0;
        let local = fields
            .next()
            .and_then(|v| v.rsplit_once(':'))
            .context(UNKNOWN)?;
        if local.1.parse::<u16>()? == port {
            peers.insert(
                peer.trim_matches(['[', ']'])
                    .parse::<IpAddr>()?
                    .to_canonical(),
            );
        }
    }
    Ok(peers)
}

async fn protected(
    port: u16,
    run: &impl AsyncFn(&str, &[&str]) -> Result<String>,
) -> Result<(BTreeSet<IpAddr>, BTreeSet<IpAddr>)> {
    let settings = run("/usr/sbin/sshd", &["-T"]).await?;
    let ports = settings
        .lines()
        .filter_map(|line| line.strip_prefix("port "))
        .map(str::parse::<u16>)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(
        ports == [port],
        "Порт SSH не совпал с единственным портом правила"
    );
    let sockets = run("/usr/bin/ss", &["-Htn", "state", "established"]).await?;
    let peers = ssh_peers(&sockets, port)?;
    let raw = run("/usr/sbin/ip", &["-j", "address", "show"]).await?;
    let mut local = BTreeSet::new();
    for link in serde_json::from_str::<Vec<Value>>(&raw)? {
        for addr in link["addr_info"].as_array().context(UNKNOWN)? {
            local.insert(text(addr, "local")?.parse::<IpAddr>()?.to_canonical());
        }
    }
    ensure!(!local.is_empty(), UNKNOWN);
    Ok((peers, local))
}

#[derive(Clone, Copy, Debug)]
enum Change {
    Ban(IpAddr),
    Unban(IpAddr),
    Rule(&'static str, i64),
}

fn review(
    status: &Status,
    request: &Value,
    peers: &BTreeSet<IpAddr>,
    local: &BTreeSet<IpAddr>,
) -> Result<(Change, Value)> {
    ensure!(status.writable, "{}", status.reason);
    let rules = status.rules.as_ref().context(UNKNOWN)?;
    let at = match request.get("prepared") {
        Some(v) => v.as_i64().context("Укажите время проверки")?,
        None => now(),
    };
    ensure!(
        at <= now() && at > now() - 120,
        "План устарел. Проверьте последствия ещё раз"
    );
    let action = text(request, "action")?;
    ensure!(
        request
            .as_object()
            .is_some_and(|obj| obj.keys().all(|key| matches!(
                key.as_str(),
                "request_id"
                    | "action"
                    | "caller_ip"
                    | "prepared"
                    | "plan"
                    | "verified_access"
                    | "confirm"
            ) || if action == "rule" {
                matches!(key.as_str(), "field" | "value")
            } else {
                key == "ip"
            })),
        "Проверьте параметры защиты SSH"
    );
    let caller = field(request, "caller_ip")
        .parse::<IpAddr>()
        .ok()
        .map(|ip| ip.to_canonical());
    let mut proof =
        json!({"action":action,"prepared":at,"jail":"sshd","port":rules.port,"rules":rules});
    let change = if action == "unban" {
        let ip = parse_ip(text(request, "ip")?)?;
        let ban = status
            .blocked
            .iter()
            .find(|row| row.ip == ip)
            .context("Адрес больше не заблокирован в sshd")?;
        proof["ip"] = json!(ip);
        proof["ticket"] = json!(ban);
        proof["impact"] = json!(
            "Fail2ban снимет блокировку только в правиле sshd. Другие правила останутся. При новых отказах адрес может быть заблокирован снова."
        );
        Change::Unban(ip)
    } else {
        let owner=caller.filter(|ip|crate::observation::public(*ip))
            .context("Не удалось подтвердить внешний адрес администратора. Через туннель, приватный адрес или неизвестный прокси блокировки и усиление правил недоступны")?;
        match action {
            "ban" => {
                let ip = parse_ip(text(request, "ip")?)?;
                ensure!(
                    crate::observation::public(ip)
                        && !local.contains(&ip)
                        && ip != owner
                        && !peers.contains(&ip)
                        && !covered(&rules.ignored, ip)?,
                    "Нельзя блокировать адрес администратора, сервера, активного подключения или доверенной сети"
                );
                ensure!(
                    !status.blocked.iter().any(|b| b.ip == ip),
                    "Адрес уже заблокирован"
                );
                ensure!(
                    (1..=86400).contains(&rules.bantime),
                    "Для ручной блокировки текущий срок правила не должен превышать сутки"
                );
                proof["ip"] = json!(ip);
                proof["impact"] = json!(format!(
                    "Правило sshd затронет все подключения с этого IP к TCP-порту {} на {} с. Если адрес общий, пострадают и другие пользователи. Для восстановления выберите адрес и снимите блокировку.",
                    rules.port, rules.bantime
                ));
                Change::Ban(ip)
            }
            "rule" => {
                ensure!(
                    covered(&rules.ignored, owner)?,
                    "Сначала добавьте проверенный адрес администратора в исключения sshd на сервере"
                );
                for ip in peers {
                    ensure!(
                        covered(&rules.ignored, *ip)?,
                        "Не все активные SSH-подключения защищены исключениями. Изменения заблокированы"
                    );
                }
                let value = request["value"].as_i64().context("Укажите целое число")?;
                let (key, old) = match field(request, "field") {
                    "maxretry" if (3..rules.maxretry).contains(&value) => {
                        ("maxretry", rules.maxretry)
                    }
                    "findtime" if value > rules.findtime && value <= 86400 => {
                        ("findtime", rules.findtime)
                    }
                    "bantime" if value > rules.bantime && value <= 86400 => {
                        ("bantime", rules.bantime)
                    }
                    _ => bail!(
                        "Можно только усилить защиту. Минимум три отказа, максимальный срок или интервал наблюдения — сутки"
                    ),
                };
                proof["field"] = json!(key);
                proof["before"] = json!(old);
                proof["value"] = json!(value);
                proof["impact"] = json!(
                    "Усиление затронет всех клиентов SSH. Изменится одно правило работающей службы. При перезагрузке правил или службы вернутся настройки из файлов сервера."
                );
                Change::Rule(key, value)
            }
            _ => bail!("Выберите блокировку, снятие блокировки или изменение правила"),
        }
    };
    proof["plan"] = json!(digest(serde_json::to_vec(&(
        "fail2ban-sshd-v1",
        &proof,
        caller,
        peers,
        local
    ))?));
    Ok((change, proof))
}

async fn apply(
    status: &Status,
    request: &Value,
    change: Change,
    mut proof: Value,
    run: &impl AsyncFn(&[&str]) -> Result<String>,
) -> Result<Value> {
    ensure!(
        request["confirm"] == true
            && request["verified_access"] == true
            && request["plan"] == proof["plan"]
            && request["prepared"] == proof["prepared"],
        "Проверьте резервный вход, правило и последствия ещё раз"
    );
    let mut expected = status.rules.clone().context(UNKNOWN)?;
    let (key, value) = match change {
        Change::Ban(ip) => ("banip", ip.to_string()),
        Change::Unban(ip) => ("unbanip", ip.to_string()),
        Change::Rule(key, value) => {
            match key {
                "maxretry" => expected.maxretry = value,
                "findtime" => expected.findtime = value,
                "bantime" => expected.bantime = value,
                _ => bail!(UNKNOWN),
            }
            (key, value.to_string())
        }
    };
    let outcome = run(&["set", "sshd", key, &value])
        .await
        .context(UNCERTAIN)?;
    if !matches!(change, Change::Rule(..)) {
        ensure!(outcome == "1", UNCERTAIN);
    }
    let fresh = inspect(true, run).await;
    ensure!(
        fresh.writable && fresh.rules.as_ref() == Some(&expected),
        UNCERTAIN
    );
    match change {
        Change::Ban(ip) => ensure!(
            fresh
                .blocked
                .iter()
                .any(|b| b.ip == ip && b.seconds == Some(expected.bantime)),
            UNCERTAIN
        ),
        Change::Unban(ip) => ensure!(!fresh.blocked.iter().any(|b| b.ip == ip), UNCERTAIN),
        Change::Rule(..) => {}
    }
    proof["applied"] = json!(true);
    Ok(proof)
}

pub(super) async fn execute(op: &str, data: &Value) -> Result<Value> {
    let installed = std::fs::symlink_metadata(CLIENT)
        .is_ok_and(|info| info.is_file() && info.uid() == 0 && info.mode() & 0o022 == 0);
    let client = async |args: &[&str]| run_command(CLIENT, args).await;
    let status = inspect(installed, &client).await;
    if op == "ssh-protection" {
        let mut view = serde_json::to_value(&status)?;
        let recent = journal(now() - 600, false).await.ok();
        view["journal"] = json!(recent.is_some());
        view["partial"] = json!(recent.as_ref().is_some_and(|(_, part)| *part));
        if let Some((events, _)) = recent {
            for row in view["blocked"].as_array_mut().into_iter().flatten() {
                let failures = events
                    .iter()
                    .filter(|e| !e.accepted && row["ip"] == e.ip.to_string())
                    .count();
                row["recent_failures"] = json!(failures);
            }
        }
        return Ok(view);
    }
    ensure!(status.writable, "{}", status.reason);
    let (peers, local) = if data["action"] == "unban" {
        (BTreeSet::new(), BTreeSet::new())
    } else {
        protected(status.rules.as_ref().context(UNKNOWN)?.port,&run_command).await
            .context("Не удалось подтвердить порт SSH, адреса сервера или активные соединения. Изменение запрещено")?
    };
    let (change, proof) = review(&status, data, &peers, &local)?;
    if op == "ssh-protection-plan" {
        return Ok(proof);
    }
    ensure!(op == "ssh-protection-apply", UNKNOWN);
    apply(&status, data, change, proof, &client).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn confirmed(plan: &Value) -> Value {
        json!({"prepared":plan["prepared"],"plan":plan["plan"],"confirm":true,"verified_access":true})
    }

    #[tokio::test]
    async fn ubuntu_nftables_and_partial_lists_are_distinguished_from_custom_jails() -> Result<()> {
        let mode = Cell::new("standard");
        let fixture = async |args: &[&str]| -> Result<String> {
            let mode = mode.get();
            Ok(match args {
                ["status"] => "Status\n`- Jail list:\tsshd, recidive",
                ["get","sshd","maxretry"] => "4",
                ["get","sshd","findtime"] => "300",
                ["get","sshd","bantime"] => "600",
                ["get","sshd","bantime.increment"] => "False",
                ["get","sshd","ignoreip"] => if mode=="ignored"{"These IP addresses/networks are ignored:\n`- not-an-address"}else{"No IP address/network is ignored"},
                ["get","sshd","actions"] => if mode=="multiple"{"The jail sshd has the following actions:\nnftables, notify"}else{"The jail sshd has the following actions:\nnftables"},
                ["get","sshd","action","nftables","protocol"] => "tcp",
                ["get","sshd","action","nftables","name"] => "sshd",
                ["get","sshd","action","nftables","port"] => "ssh",
                ["get","sshd","action","nftables","actionban"] => r"nft add element inet f2b-table <addr_set> \{ <ip> \}",
                ["get","sshd","action","nftables","actionunban"] => r"nft delete element inet f2b-table <addr_set> \{ <ip> \}",
                ["get","sshd","action","nftables","actionstart"] => {
                    let start = r"nft add table inet f2b-table
nft -- add chain inet f2b-table f2b-chain \{ type filter hook input priority -1 \; \}
nft add set inet f2b-table <addr_set> \{ type <addr_type>\; \}
for proto in $(echo 'tcp' | sed 's/,/ /g'); do
nft add rule inet f2b-table f2b-chain $proto dport \{ $(echo 'ssh' | sed s/:/-/g) \} <addr_family> saddr @<addr_set> reject
done";
                    return Ok(match mode{
                        "custom"=> format!("{start}\nprivate-action"),
                        "allports"=> start.replace("$proto dport", "meta l4proto"),
                        "port"=> start.replace("'ssh'","'2323'"),
                        _=> start.to_owned()
                    })
                }
                ["get","sshd","action","nftables","actioncheck"] => r"nft list chain inet f2b-table f2b-chain | grep -q '@<addr_set>[ \t]'",
                ["get","sshd","banip","--with-time"] => match mode {
                    "addresses"|"bad"|"empty"=>bail!("unavailable"),
                    "timed"=>"192.0.2.19 \t2026-12-28 09:00:01 + 600 = 2026-12-28 09:10:01",
                    _=>""
                },
                ["get","sshd","banip"] => match mode{
                    "addresses"=>"192.0.2.19 2001:db8::1",
                    "empty"=>"",
                    _=>"not-an-address"
                },
                _=>panic!("unexpected Fail2ban arguments: {args:?}")
            }.into())
        };
        let status = inspect(true, &fixture).await;
        assert!(status.writable, "{}", status.reason);
        assert_eq!(status.rules.as_ref().unwrap().port, 22);
        for scenario in [
            "standard",
            "timed",
            "allports",
            "custom",
            "port",
            "multiple",
            "ignored",
            "addresses",
            "empty",
            "bad",
        ] {
            mode.set(scenario);
            let state = inspect(true, &fixture).await;
            let view = serde_json::to_value(&state)?;
            assert_eq!(
                state.writable,
                matches!(scenario, "standard" | "timed"),
                "{scenario}"
            );
            assert_eq!(view["blocked_known"], scenario != "bad", "{scenario}");
            assert_eq!(
                state.blocked.len(),
                match scenario {
                    "addresses" => 2,
                    "timed" => 1,
                    _ => 0,
                }
            );
            if !state.writable {
                assert!(state.running && state.reason != UNKNOWN);
                if matches!(scenario, "allports" | "custom" | "port") {
                    assert_eq!(view["rules"]["port"], 0);
                }
                assert!(
                    review(
                        &state,
                        &json!({"action":"unban","ip":"192.0.2.19"}),
                        &BTreeSet::new(),
                        &BTreeSet::new()
                    )
                    .is_err()
                );
            }
            if scenario == "ignored" {
                assert_eq!(view["observed"]["maxretry"], 4);
                assert!(view["observed"]["ignored"].is_null());
            }
            assert!(!view.to_string().contains("private-action"));
        }
        Ok(())
    }

    #[tokio::test]
    async fn ssh_jail_changes_bind_the_operator_and_require_verified_consequences() -> Result<()> {
        let rules = Cell::new(5);
        let mode = Cell::new("standard");
        let addresses = RefCell::new(String::new());
        let writes = Cell::new(0);
        let fixture = async |args: &[&str]| -> Result<String> {
            Ok(match args{
                ["status"]=>"Status\n|- Number of jail:\t1\n`- Jail list:\tsshd".into(),
                ["get","sshd","maxretry"]=>rules.get().to_string(),
                ["get","sshd","bantime"|"findtime"]=>"600".into(),
                ["get","sshd","bantime.increment"]=>"None".into(),
                ["get","sshd","ignoreip"]=>"These IP addresses/networks are ignored:\n|- 127.0.0.0/8\n|- 8.8.8.0/24\n`- ::1".into(),
                ["get","sshd","banip","--with-time"]=>addresses.borrow().clone(),
                ["get","sshd","actions"]=>format!("The jail sshd has the following actions:\n{}",
                    if mode.get()=="unsupported"{"custom-script"}else{"iptables-multiport"}),
                ["get","sshd","action","iptables-multiport",key]=>match *key{
                    "protocol"=>"tcp","port"=>"ssh","name"=>"sshd",
                    "actionstart"=>return Ok(IPT_START.replace("<ports>","-m multiport --dports ssh")),
                    "actioncheck"=>return Ok(IPT_CHECK.replace("<ports>","-m multiport --dports ssh")),
                    "actionban"=>"<iptables> -I f2b-sshd 1 -s <ip> -j <blocktype>",
                    "actionunban"=>"<iptables> -D f2b-sshd -s <ip> -j <blocktype>",
                    _=>panic!("Unexpected action property")
                }.into(),
                ["set","sshd",key,value]=>{
                    writes.set(writes.get()+1);
                    match *key{
                        "banip" if mode.get()=="unconfirmed"=>{},
                        "banip"=>{addresses.replace(format!("{value} \t2026-12-28 10:09:41 + 600 = 2026-12-28 10:19:41"));},
                        "unbanip"=>{addresses.replace(String::new());},
                        "maxretry"=>{rules.set(value.parse()?);},
                        _=>panic!("Unexpected mutation"),
                    }
                    "1".into()
                }
                _=>panic!("Unexpected Fail2ban arguments: {args:?}")
            })
        };
        let empty = BTreeSet::new();
        let initial = inspect(true, &fixture).await;
        assert!(initial.writable);
        let ip = "9.9.9.9";
        let request = json!({"action":"ban","ip":ip,"caller_ip":"8.8.8.8","prepared":now()});
        let (change, proof) = review(&initial, &request, &empty, &empty)?;
        assert_eq!(proof["port"], 22);
        for (key, value) in [
            ("caller_ip", json!(null)),
            ("caller_ip", json!("127.0.0.1")),
            ("caller_ip", json!(ip)),
            ("ip", json!("8.8.8.4")),
            ("ip", json!("::1")),
            ("ip", json!("192.168.3.4")),
            ("ip", json!("malformed")),
            ("prepared", json!(now() - 130)),
            ("command", json!("unsupported")),
        ] {
            let mut denied = request.clone();
            denied[key] = value;
            assert!(review(&initial, &denied, &empty, &empty).is_err());
        }
        let busy = BTreeSet::from([ip.parse()?]);
        assert!(review(&initial, &request, &busy, &empty).is_err());
        assert!(review(&initial, &request, &empty, &busy).is_err());
        assert!(
            apply(&initial, &request, change, proof.clone(), &fixture)
                .await
                .is_err()
        );
        let mut next = request.clone();
        next["caller_ip"] = json!("8.8.8.9");
        let stale = review(&initial, &next, &empty, &empty)?.1;
        assert!(
            apply(&initial, &confirmed(&proof), change, stale, &fixture)
                .await
                .is_err()
        );
        assert_eq!(writes.get(), 0);
        mode.set("unconfirmed");
        assert!(
            apply(
                &initial,
                &confirmed(&proof),
                change,
                proof.clone(),
                &fixture
            )
            .await
            .is_err()
        );
        mode.set("standard");
        let receipt = apply(&initial, &confirmed(&proof), change, proof, &fixture).await?;
        assert_eq!(receipt["applied"], true);
        let active = inspect(true, &fixture).await;
        assert!(review(&active, &request, &empty, &empty).is_err());
        let (lift, plan) = review(&active, &json!({"action":"unban","ip":ip}), &empty, &empty)?;
        assert_eq!(plan["ticket"]["seconds"], 600);
        assert!(apply(&active, &confirmed(&plan), lift, plan, &fixture).await?["applied"] == true);
        assert!(inspect(true, &fixture).await.blocked.is_empty());
        let rule = json!({"action":"rule","field":"maxretry","value":4,"caller_ip":"8.8.8.8"});
        let (tighten, plan) = review(&initial, &rule, &empty, &empty)?;
        assert!(review(&initial, &rule, &busy, &empty).is_err());
        apply(&initial, &confirmed(&plan), tighten, plan, &fixture).await?;
        assert_eq!(rules.get(), 4);
        let mut weak = rule;
        weak["value"] = json!(7);
        assert!(review(&initial, &weak, &empty, &empty).is_err());
        mode.set("unsupported");
        let unknown = inspect(true, &fixture).await;
        assert!(!unknown.writable && unknown.running);
        assert!(review(&unknown, &request, &empty, &empty).is_err());
        assert!(!inspect(false, &fixture).await.installed);
        let stopped = async |_: &[&str]| -> Result<String> { bail!("no service") };
        assert!(!inspect(true, &stopped).await.running);
        Ok(())
    }

    #[tokio::test]
    async fn protect_listeners_and_all_active_ssh_peers_before_blocking() -> Result<()> {
        let run = async |binary: &str, args: &[&str]| -> Result<String> {
            Ok(match (binary,args) {
                ("/usr/sbin/sshd",["-T"])=>"port 22\n".into(),
                ("/usr/bin/ss",["-Htn","state","established"])=>"0 0 192.0.2.1:22 192.0.2.3:56233\n0 0 [::1]:22 [2001:db8::1]:50002\n0 0 192.0.2.1:443 192.0.2.5:53128".into(),
                ("/usr/sbin/ip",["-j","address","show"])=>json!([{"addr_info":[{"local":"192.0.2.1"}]}]).to_string(),
                _=>panic!("Unexpected program"),
            })
        };
        let (peers, local) = protected(22, &run).await?;
        assert_eq!(
            peers,
            BTreeSet::from(["192.0.2.3".parse()?, "2001:db8::1".parse()?])
        );
        assert_eq!(local, BTreeSet::from(["192.0.2.1".parse()?]));
        assert!(protected(3333, &run).await.is_err());
        assert!(covered(&["2001:db8::/32".into()], "2001:db8::4".parse()?)?);
        assert!(network("192.0.2.5/24").is_err());
        assert!(bans("192.0.2.5 not a date").is_err());
        assert_eq!(
            run_command("/usr/bin/printf", &["%s", "fixture"]).await?,
            "fixture"
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires isolated Fail2ban responses from tests/check_ssh_protection.sh"]
    async fn live_ubuntu_fail2ban_list_and_recovery() -> Result<()> {
        let payload: Value =
            serde_json::from_slice(&std::fs::read(std::env::var("ARIVO_FAIL2BAN_SAMPLE")?)?)?;
        for key in ["blocked", "released"] {
            let read = async |args: &[&str]| -> Result<String> {
                Ok(payload[key][args.join(" ")]
                    .as_str()
                    .context("missing live response")?
                    .to_owned())
            };
            let view = inspect(true, &read).await;
            assert!(view.installed && view.running && view.jails == ["sshd"]);
            assert!(
                !view.writable,
                "The deliberately inert test action must remain read-only"
            );
            let rule = view.rules.context("Missing jail rules")?;
            assert_eq!(rule.bantime, 600);
            assert_eq!(rule.maxretry, if key == "blocked" { 5 } else { 4 });
            if key == "blocked" {
                assert_eq!(view.blocked.len(), 1);
                assert_eq!(view.blocked[0].ip, "192.0.2.19".parse::<IpAddr>()?);
                assert_eq!(view.blocked[0].seconds, Some(600));
                assert!(view.blocked[0].until.is_some());
            } else {
                assert!(view.blocked.is_empty());
            }
        }
        // The daemon above always uses the inert action. Check the real
        // package's expanded defaults separately, without running a firewall.
        for key in ["nftables", "iptables", "nftables-allports"] {
            let action = key.trim_end_matches("-allports");
            let read = async |args: &[&str]| -> Result<String> {
                match args {
                    ["get", "sshd", "actions"] => Ok(format!(
                        "The jail sshd has the following actions:\n{action}"
                    )),
                    ["get", "sshd", "bantime.increment"] => Ok("False".into()),
                    ["get", "sshd", "action", name, property] if *name == action => {
                        Ok(payload["stock"][key][*property]
                            .as_str()
                            .context("missing stock property")?
                            .to_owned())
                    }
                    _ => Ok(payload["released"][args.join(" ")]
                        .as_str()
                        .context("missing live response")?
                        .to_owned()),
                }
            };
            let status = inspect(true, &read).await;
            assert_eq!(
                status.writable,
                key != "nftables-allports",
                "{key}: {}",
                status.reason
            );
        }
        Ok(())
    }
}
