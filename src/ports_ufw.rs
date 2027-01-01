//! UFW owns user.rules. Read its structured tuples, never execute text from a
//! status report. Even a seemingly harmless "allow" can replace a manual rule.
use crate::{
    broker::{output, program},
    language::{Msg, Text},
    runtime::read_limited,
    util::{digest, write_atomic},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::BTreeSet,
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
};

const UFW: &str = "/usr/sbin/ufw";
const FILES: [&str; 2] = ["ufw/user.rules", "ufw/user6.rules"];
const ANY: [&str; 2] = ["0.0.0.0/0", "::/0"];
const MARK: &str = "Arivo Ports";
const STALE: Msg = Msg("server.port.stale");
const UNSAFE: Msg = Msg("server.port.unsafe");

pub(super) fn network(value: &str) -> Result<(IpAddr, u8)> {
    let (address, prefix) = value
        .split_once('/')
        .map_or((value, None), |(a, n)| (a, Some(n)));
    let ip = address
        .parse::<IpAddr>()
        .map_err(|e| crate::language::Msg("server.gateway.cidr").because(e))?;
    let width = if ip.is_ipv4() { 32 } else { 128 };
    let bits = if let Some(prefix) = prefix {
        let n = prefix
            .parse::<u8>()
            .map_err(|e| crate::language::Msg("server.gateway.prefix").because(e))?;
        ensure!(
            n <= width && n.to_string() == prefix,
            crate::language::Msg("server.gateway.prefix")
        );
        n
    } else {
        width
    };
    Ok((ip, bits))
}

pub(super) fn contains(cidr: &str, ip: IpAddr) -> bool {
    let Ok((base, bits)) = network(cidr) else {
        return false;
    };
    match (base, ip) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            (u32::from(a) ^ u32::from(b)).leading_zeros() >= bits.into()
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            (u128::from(a) ^ u128::from(b)).leading_zeros() >= bits.into()
        }
        _ => false,
    }
}

fn source(text: &str) -> Result<String> {
    let (ip, bits) = network(text)?;
    let (host, width) = match ip {
        IpAddr::V4(a) => (u32::from(a).trailing_zeros(), 32),
        IpAddr::V6(a) => (u128::from(a).trailing_zeros(), 128),
    };
    ensure!(
        host >= u32::from(width - bits),
        crate::language::Msg("server.gateway.network_start")
    );
    Ok(if bits == width {
        ip.to_string()
    } else {
        format!("{ip}/{bits}")
    })
}

pub(super) fn ranges(text: &str) -> Result<Vec<(u16, u16)>> {
    let port = |p: &str| {
        let n = p
            .parse::<u16>()
            .map_err(|e| crate::language::Msg("server.gateway.range").because(e))?;
        ensure!(
            n > 0 && n.to_string() == p,
            crate::language::Msg("server.gateway.port_number")
        );
        Ok::<_, anyhow::Error>(n)
    };
    ensure!(
        text.len() <= 96,
        crate::language::Msg("server.gateway.too_many_ports")
    );
    let mut result = Vec::new();
    let mut count = 0;
    for segment in text.split(',') {
        let range = if let Some((a, b)) = segment.split_once(':') {
            count += 1;
            let (low, high) = (port(a)?, port(b)?);
            ensure!(low < high, crate::language::Msg("server.gateway.range_end"));
            (low, high)
        } else {
            let n = port(segment)?;
            (n, n)
        };
        count += 1;
        ensure!(
            count <= 15 && result.last().is_none_or(|&(_, end)| range.0 > end),
            crate::language::Msg("server.gateway.port_order")
        );
        result.push(range);
    }
    Ok(result)
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(super) struct Rule {
    pub family: usize,
    pub policy: String,
    pub protocol: String,
    pub port: String,
    pub destination: String,
    pub source_port: String,
    pub source: String,
    pub profile: String,
    pub source_profile: String,
    pub direction: String,
    pub logging: String,
    pub comment: String,
}

impl Rule {
    pub fn parse(line: &str, family: usize) -> Result<Self> {
        let (fields, encoded) = line.split_once(" comment=").unwrap_or((line, ""));
        let fields: Vec<_> = fields.split_ascii_whitespace().collect();
        ensure!(
            (6..=9).contains(&fields.len()),
            crate::language::Msg("server.gateway.ufw_format")
        );
        let (action, logging) = fields[0].split_once('_').unwrap_or((fields[0], ""));
        let profile = |n: usize| {
            if fields.len() >= 8 && fields[n] != "-" {
                fields[n].replace("%20", " ")
            } else {
                String::new()
            }
        };
        let direction = if action.starts_with("route:") {
            format!(
                "route {}",
                if fields.len() % 2 == 1 {
                    fields[fields.len() - 1]
                } else {
                    "in"
                }
            )
        } else if fields.len() % 2 == 1 {
            fields[fields.len() - 1].to_owned()
        } else {
            "in".to_owned()
        };
        let comment =
            String::from_utf8(data_encoding::HEXLOWER.decode(encoded.trim().as_bytes())?)?;
        Ok(Self {
            family,
            policy: action.trim_start_matches("route:").to_owned(),
            protocol: fields[1].to_owned(),
            port: fields[2].to_owned(),
            destination: fields[3].to_owned(),
            source_port: fields[4].to_owned(),
            source: fields[5].to_owned(),
            profile: profile(6),
            source_profile: profile(7),
            direction,
            logging: logging.to_owned(),
            comment,
        })
    }

    pub fn id(&self) -> String {
        digest(serde_json::to_vec(self).expect("serializable rule"))
    }

    pub fn incoming(&self) -> bool {
        self.direction == "in" || self.direction.starts_with("in_")
    }

    pub fn matches(&self, port: u16, protocol: &str) -> bool {
        self.incoming()
            && (self.protocol == "any" || self.protocol == protocol)
            && (self.port == "any"
                || ranges(&self.port)
                    .is_ok_and(|r| r.iter().any(|&(a, b)| (a..=b).contains(&port))))
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.incoming()
                && matches!(self.policy.as_str(), "allow" | "deny" | "reject" | "limit")
                && matches!(self.protocol.as_str(), "tcp" | "udp" | "any")
                && matches!(self.logging.as_str(), "" | "log" | "log-all")
                && self.source_profile.is_empty(),
            crate::language::Msg("server.gateway.incoming")
        );
        ranges(&self.port)?;
        if self.source_port != "any" {
            ranges(&self.source_port)?;
        }
        ensure!(
            self.protocol != "any" || !self.port.contains([',', ':']),
            crate::language::Msg("server.gateway.transport")
        );
        for text in [&self.source, &self.destination] {
            ensure!(
                source(text)? == *text && usize::from(text.contains(':')) == self.family,
                crate::language::Msg("server.gateway.rule_family")
            );
        }
        if let Some(iface) = self.direction.strip_prefix("in_") {
            ensure!(
                !iface.is_empty()
                    && iface.len() <= 15
                    && !iface.starts_with('-')
                    && iface
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.:+-".contains(&c)),
                crate::language::Msg("server.gateway.interface")
            );
        }
        for text in [&self.comment, &self.profile] {
            ensure!(
                text.len() <= 255
                    && !text.starts_with('-')
                    && !text.contains('\'')
                    && !text.chars().any(char::is_control),
                crate::language::Msg("server.gateway.profile")
            );
        }
        Ok(())
    }

    fn selector(&self, other: &Self) -> bool {
        self.family == other.family
            && self.port == other.port
            && self.protocol == other.protocol
            && self.source == other.source
            && self.destination == other.destination
            && self.direction == other.direction
            && self.source_port == other.source_port
            && self.profile == other.profile
            && self.source_profile == other.source_profile
    }

    pub fn receipt(&self, dir: &Path) -> Option<PathBuf> {
        // Only a matching receipt marks an installer/route rule as disposable.
        if self.policy != "allow"
            || self.protocol != "tcp"
            || self.source != ANY[self.family]
            || self.direction != "in"
            || self.source_port != "any"
            || !self.profile.is_empty()
            || !self.logging.is_empty()
            || self.port.parse::<u16>().is_err()
        {
            return None;
        }
        for label in [
            "acme".to_owned(),
            "http".to_owned(),
            "https".to_owned(),
            format!("route-{}", self.port),
        ] {
            if let Some(uuid) = self.comment.strip_prefix(&format!("Arivo-{label}-"))
                && uuid::Uuid::try_parse(uuid).is_ok()
            {
                let file = dir.join(format!("ufw-{label}"));
                let bytes = read_limited(&file, 256).ok()?;
                if std::str::from_utf8(&bytes)
                    .ok()?
                    .split_ascii_whitespace()
                    .eq([&*self.destination, &*self.port, uuid])
                {
                    return Some(file);
                }
            }
        }
        None
    }

    pub fn owner(&self, dir: &Path) -> Msg {
        if self.receipt(dir).is_some() {
            Msg("server.port.automatic")
        } else if self.comment == MARK {
            Msg("server.port.manual_owner")
        } else {
            Msg("server.port.custom")
        }
    }

    pub fn summary(&self) -> Text {
        let action = match self.policy.as_str() {
            "allow" => Msg("server.port.allow"),
            "deny" => Msg("server.port.deny"),
            "reject" => Msg("server.port.reject"),
            _ => Msg("server.port.limit"),
        };
        let protocol = if self.protocol == "any" {
            Msg("server.port.both").presentation()
        } else {
            Text::literal(self.protocol.to_uppercase())
        };
        let port = if self.port == "any" {
            Msg("server.port.any").presentation()
        } else {
            Text::literal(self.port.replace(':', "-"))
        };
        let interface = self.direction.strip_prefix("in_");
        let sender = self.source_port != "any";
        let key = match (interface.is_some(), sender) {
            (false, false) => "server.port.rule",
            (true, false) => "server.port.rule_interface",
            (false, true) => "server.port.rule_source",
            (true, true) => "server.port.rule_interface_source",
        };
        let mut args = json!({"action":action.presentation(),"protocol":protocol,"port":port,
            "source":self.source,"destination":self.destination});
        if let Some(name) = interface {
            args["interface"] = json!(name);
        }
        if sender {
            args["sender"] = json!(self.source_port);
        }
        Text { key, args }
    }

    fn args(&self) -> Result<Vec<String>> {
        self.validate()?;
        let mut args = vec![self.policy.clone(), "in".into()];
        if let Some(iface) = self.direction.strip_prefix("in_") {
            args.extend(["on".into(), iface.into()]);
        }
        if !self.logging.is_empty() {
            args.push(self.logging.clone());
        }
        if self.protocol != "any" && self.profile.is_empty() {
            args.extend(["proto".into(), self.protocol.clone()]);
        }
        args.extend(["from".into(), self.source.clone()]);
        if self.source_port != "any" {
            args.extend(["port".into(), self.source_port.clone()]);
        }
        args.extend(["to".into(), self.destination.clone()]);
        if self.profile.is_empty() {
            args.extend(["port".into(), self.port.clone()]);
        } else {
            args.extend(["app".into(), self.profile.clone()]);
        }
        if !self.comment.is_empty() {
            args.extend(["comment".into(), self.comment.clone()]);
        }
        Ok(args)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    pub action: String,
    #[serde(default)]
    pub rule: String,
    #[serde(default)]
    pub port: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub policy: String,
}

pub(super) struct Plan {
    pub old: Option<Rule>,
    pub new: Vec<Rule>,
    pub summary: Text,
    pub receipt: Option<PathBuf>,
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct Firewall {
    pub active: bool,
    pub inactive: bool,
    pub default: String,
    pub ipv6: bool,
    pub reason: Option<&'static str>,
    pub rules: Vec<Rule>,
    pub unknown: Vec<String>,
    pub raw: [String; 2],
}

impl Firewall {
    pub fn fingerprint(&self) -> Result<String> {
        Ok(digest(serde_json::to_vec(&(
            &self.raw,
            self.ipv6,
            &self.default,
        ))?))
    }

    pub fn parse(status: &str, ipv6: bool, raw: [String; 2]) -> Self {
        let active = status.lines().any(|line| line == "Status: active");
        let default = status
            .lines()
            .find_map(|line| {
                line.strip_prefix("Default: ")?
                    .split_once(" (incoming)")
                    .map(|x| x.0)
            })
            .unwrap_or_default();
        let mut result = Self {
            active,
            inactive: status.trim() == "Status: inactive",
            default: default.into(),
            ipv6,
            raw,
            ..Default::default()
        };
        for (family, file) in result.raw.iter().enumerate() {
            for line in file
                .lines()
                .filter_map(|line| line.strip_prefix("### tuple ### "))
            {
                match Rule::parse(line, family) {
                    Ok(rule) => result.rules.push(rule),
                    Err(_) => result.unknown.push(
                        line.split(" comment=")
                            .next()
                            .unwrap_or("")
                            .chars()
                            .take(180)
                            .collect(),
                    ),
                }
            }
        }
        result.reason = if !active {
            Some("server.port.disabled")
        } else if !matches!(default, "allow" | "deny" | "reject")
            || !result.unknown.is_empty()
            || result.raw[0].is_empty()
            || ipv6 && result.raw[1].is_empty()
        {
            Some("server.port.partial")
        } else {
            None
        };
        result
    }

    pub fn editable(&self, rule: &Rule) -> bool {
        self.reason.is_none()
            && (rule.family == 0 || self.ipv6)
            && rule.validate().is_ok()
            && self
                .rules
                .iter()
                .filter(|r| {
                    rule.selector(r)
                        || !rule.profile.is_empty()
                            && r.profile == rule.profile
                            && rule.source == r.source
                            && rule.destination == r.destination
                            && r.direction == rule.direction
                })
                .count()
                == 1
    }

    pub fn plan(&self, change: &Change, dir: &Path) -> Result<Plan> {
        ensure!(
            self.reason.is_none() && self.active,
            Text {
                key: "server.port.read_only",
                args: json!({"reason":Msg(self.reason.unwrap_or("server.port.disabled")).presentation()})
            }
        );
        let old = match change.action.as_str() {
            "add" if change.rule.is_empty() => None,
            "edit" | "delete" => {
                let rule = self
                    .rules
                    .iter()
                    .find(|r| r.id() == change.rule)
                    .ok_or(STALE)?;
                ensure!(
                    self.editable(rule),
                    crate::language::Msg("server.gateway.rule_group")
                );
                Some(rule.clone())
            }
            _ => bail!(crate::language::Msg("server.gateway.rule_action")),
        };
        let receipt = old.as_ref().and_then(|r| r.receipt(dir));
        let mut new = Vec::new();
        if change.action == "delete" {
            ensure!(
                change.port.is_empty()
                    && change.source.is_empty()
                    && change.protocol.is_empty()
                    && change.policy.is_empty(),
                crate::language::Msg("server.gateway.single")
            );
        } else {
            let port = change.port.replace('-', ":");
            let protocol = match change.protocol.as_str() {
                "both" => "any",
                "tcp" => "tcp",
                "udp" => "udp",
                _ => bail!(crate::language::Msg("server.gateway.protocol")),
            };
            let sources = if change.source == "any" {
                match &old {
                    Some(rule) => vec![ANY[rule.family].to_owned()],
                    None => ANY[..=usize::from(self.ipv6)]
                        .iter()
                        .map(|s| s.to_string())
                        .collect(),
                }
            } else {
                vec![source(&change.source)?]
            };
            for src in sources {
                let family = usize::from(src.contains(':'));
                ensure!(
                    family == 0 || self.ipv6,
                    crate::language::Msg("server.gateway.ipv6_disabled")
                );
                let mut next = if let Some(rule) = &old {
                    ensure!(
                        rule.family == family,
                        crate::language::Msg("server.gateway.preserve_family")
                    );
                    rule.clone()
                } else {
                    Rule {
                        family,
                        policy: String::new(),
                        protocol: String::new(),
                        port: String::new(),
                        destination: ANY[family].into(),
                        source_port: "any".into(),
                        source: String::new(),
                        profile: String::new(),
                        source_profile: String::new(),
                        direction: "in".into(),
                        logging: String::new(),
                        comment: MARK.into(),
                    }
                };
                if next.port != port || next.protocol != protocol {
                    next.profile.clear();
                }
                next.source = src;
                next.port = port.clone();
                next.protocol = protocol.into();
                next.policy = change.policy.clone();
                next.validate()?;
                ensure!(
                    Some(&next) != old.as_ref(),
                    crate::language::Msg("server.gateway.unchanged")
                );
                if receipt.is_some() {
                    next.comment = MARK.into();
                }
                ensure!(
                    !self
                        .rules
                        .iter()
                        .any(|r| Some(r) != old.as_ref() && r.selector(&next)),
                    crate::language::Msg("server.gateway.rule_exists")
                );
                new.push(next);
            }
        }
        let summary = match (old.as_ref(), new.as_slice()) {
            (Some(before), []) => Text {
                key: "server.port.delete",
                args: json!({"old":before.summary()}),
            },
            (Some(before), [after]) => Text {
                key: "server.port.edit",
                args: json!({"old":before.summary(),"new":after.summary()}),
            },
            (None, [after]) => Text {
                key: "server.port.add",
                args: json!({"new":after.summary()}),
            },
            (None, [first, second]) => Text {
                key: "server.port.pair",
                args: json!({"new":first.summary(),"other":second.summary()}),
            },
            _ => bail!(Msg("server.gateway.rule_action")),
        };
        Ok(Plan {
            old,
            new,
            summary,
            receipt,
        })
    }
}

pub(super) struct Host<'a> {
    pub binary: &'a str,
    pub etc: &'a Path,
}

pub(super) fn host() -> Host<'static> {
    Host {
        binary: UFW,
        etc: Path::new("/etc"),
    }
}

// Verify UFW's predicted rewrite. Unselected tuples (including comments and
// their netfilter rules) must remain in the same order, byte for byte.
fn sections(raw: &str) -> Result<Vec<&str>> {
    let (top, rest) = raw.split_once("### RULES ###").ok_or(UNSAFE)?;
    // The package's pristine files have a rate-limiting footer but no
    // end marker until UFW has written its first rule for that family.
    let (body, bottom) = rest.split_once("### END RULES ###").unwrap_or(("", rest));
    if body.is_empty() {
        ensure!(
            bottom.lines().all(|l| l.is_empty()
                || l == "COMMIT"
                || l.starts_with("-A ufw-user-limit ")
                || l.starts_with("-A ufw-user-limit-accept ")
                || l.starts_with("-A ufw6-user-limit ")
                || l.starts_with("-A ufw6-user-limit-accept ")),
            UNSAFE
        );
    }
    // Outside the user section only UFW's own declarations and logging
    // helpers are expected. Never let a custom netfilter line disappear.
    for line in top.lines().chain(bottom.lines()).map(str::trim) {
        if matches!(
            line,
            "" | "*filter"
                | "COMMIT"
                | "### LOGGING ###"
                | "### END LOGGING ###"
                | "### RATE LIMITING ###"
                | "### END RATE LIMITING ###"
        ) {
            continue;
        }
        let mut words = line.split_ascii_whitespace();
        let cmd = words.next().ok_or(UNSAFE)?;
        let declaration = cmd.starts_with(':');
        let name = if declaration {
            &cmd[1..]
        } else {
            ensure!(matches!(cmd, "-A" | "-I"), UNSAFE);
            words.next().ok_or(UNSAFE)?
        };
        let chain = name
            .strip_prefix("ufw-")
            .or_else(|| name.strip_prefix("ufw6-"))
            .ok_or(UNSAFE)?;
        ensure!(
            matches!(
                chain,
                "user-limit" | "user-limit-accept" | "logging-deny" | "logging-allow"
            ) || chain.contains("-logging-")
                || declaration && matches!(chain, "user-input" | "user-output" | "user-forward"),
            UNSAFE
        );
    }
    let mut parts = body.split("### tuple ### ");
    ensure!(parts.next().unwrap_or("").trim().is_empty(), UNSAFE);
    Ok(parts.map(str::trim).collect())
}

pub(super) struct Step<'a> {
    pub before: Option<&'a Rule>,
    pub after: Option<&'a Rule>,
    pub slot: usize,
    pub prefix: Vec<String>,
}

// A transaction touches at most one tuple per family. An administrator may
// have changed other rules meanwhile. Reverse only our exact tuple, keeping
// their current entries, order and generated logging chains.
pub(crate) fn rollback_rules(
    original: &str,
    planned: &str,
    live: &str,
    family: usize,
) -> Result<String> {
    if live == original || live == planned {
        return Ok(original.into());
    }
    let before = sections(original)?;
    let after = sections(planned)?;
    let mut rows = sections(live)?;
    let slot = before
        .iter()
        .zip(&after)
        .take_while(|(a, b)| a == b)
        .count();
    let remove = after.len() >= before.len();
    let restore = before.len() >= after.len();
    ensure!(
        before
            .get(slot + usize::from(restore)..)
            .is_some_and(|tail| Some(tail) == after.get(slot + usize::from(remove)..)),
        UNSAFE
    );
    let mut position = None;
    if remove {
        let added = after[slot];
        position = rows.iter().position(|row| *row == added);
        if let Some(i) = position {
            rows.remove(i);
        } else if restore && !rows.contains(&before[slot]) {
            bail!(crate::language::Msg("server.gateway.manual_rule"));
        }
    }
    if restore && !rows.contains(&before[slot]) {
        let parse = |block: &str| Rule::parse(block.lines().next().ok_or(UNSAFE)?, family);
        let old = parse(before[slot])?;
        for row in &rows {
            ensure!(
                !old.selector(&parse(row)?),
                crate::language::Msg("server.gateway.manual_rule")
            );
        }
        // A deletion has no replacement. Use a surviving neighbour so a
        // manual prepend made during the confirmation window stays first.
        let at = position
            .or_else(|| {
                before[slot + 1..]
                    .iter()
                    .find_map(|r| rows.iter().position(|v| v == r))
            })
            .or_else(|| {
                before[..slot]
                    .iter()
                    .rev()
                    .find_map(|r| rows.iter().position(|v| v == r).map(|p| p + 1))
            })
            .unwrap_or(rows.len());
        rows.insert(at, before[slot]);
    }
    if rows == sections(live)? {
        return Ok(live.into());
    }
    let (header, rest) = live.split_once("### RULES ###").ok_or(UNSAFE)?;
    let (_, footer) = rest.split_once("### END RULES ###").ok_or(UNSAFE)?;
    let mut result = format!("{header}### RULES ###\n");
    for row in rows {
        result.push_str("\n### tuple ### ");
        result.push_str(row);
        result.push('\n');
    }
    result.push_str("\n### END RULES ###");
    result.push_str(footer);
    Ok(result)
}

// UFW numbers a multi-tuple application profile as a single CLI entry.
// The persisted rows still have distinct offsets, including inside profiles.
fn cli_count(rows: &[Rule]) -> usize {
    let mut profiles = BTreeSet::new();
    rows.iter()
        .filter(|r| {
            (r.profile.is_empty() && r.source_profile.is_empty())
                || profiles.insert((
                    r.family,
                    if r.profile.is_empty() {
                        &r.port
                    } else {
                        &r.profile
                    },
                    &r.destination,
                    if r.source_profile.is_empty() {
                        &r.source_port
                    } else {
                        &r.source_profile
                    },
                    &r.source,
                    &r.direction,
                ))
        })
        .count()
}

impl Plan {
    pub fn steps(&self, fw: &Firewall) -> Result<Vec<Step<'_>>> {
        let mut steps = Vec::new();
        let mut deleting = self.old.as_ref();
        let pos = if let Some(old) = deleting {
            fw.rules.iter().position(|r| r == old).ok_or(STALE)?
        } else {
            0
        };
        let slot = if let Some(old) = deleting {
            fw.rules[..pos]
                .iter()
                .filter(|r| r.family == old.family)
                .count()
        } else {
            0
        };
        let mut shifted = false;
        for r in &self.new {
            let mut insertion = slot;
            let (before, prefix) = match deleting {
                None => (None, vec!["prepend".into()]),
                Some(old) if old.selector(r) => (deleting.take(), vec![]),
                Some(old) => {
                    let position = cli_count(&fw.rules[..pos]) + 1;
                    if position <= pos
                        && !fw.rules[pos + 1..]
                            .iter()
                            .any(|other| other.family == old.family)
                    {
                        // The last physical index can exceed UFW's logical
                        // count. Append then delete to preserve its priority.
                        insertion += 1;
                        (None, vec![])
                    } else {
                        shifted = true;
                        (None, vec!["insert".into(), position.to_string()])
                    }
                }
            };
            steps.push(Step {
                before,
                after: Some(r),
                slot: insertion,
                prefix,
            });
        }
        if let Some(old) = deleting {
            steps.push(Step {
                before: Some(old),
                after: None,
                slot: slot + usize::from(shifted),
                prefix: vec!["delete".into()],
            });
        }
        Ok(steps)
    }
}

impl Step<'_> {
    pub fn verify(&self, current: &str, predicted: &str, slot: usize) -> Result<()> {
        let mut a = sections(current)?;
        let mut b = sections(predicted)?;
        for (sections, target) in [(&mut a, self.before), (&mut b, self.after)] {
            if let Some(rule) = target {
                ensure!(slot < sections.len(), UNSAFE);
                let mut lines = sections.remove(slot).lines();
                ensure!(
                    Rule::parse(lines.next().ok_or(UNSAFE)?, rule.family)? == *rule,
                    UNSAFE
                );
                let copies = if rule.protocol == "any" { 2 } else { 1 };
                let expected = copies
                    * ((if rule.policy == "limit" { 3 } else { 1 })
                        + if rule.logging.is_empty() { 0 } else { 3 });
                let chain = if rule.family == 0 {
                    "-A ufw-user-"
                } else {
                    "-A ufw6-user-"
                };
                ensure!(
                    lines.clone().count() == expected
                        && lines.all(|line| line.strip_prefix(chain).is_some_and(|s| s
                            .starts_with("input ")
                            || s.starts_with("logging-input "))),
                    UNSAFE
                );
            }
        }
        ensure!(a == b, UNSAFE);
        Ok(())
    }
}

impl Host<'_> {
    fn files(&self) -> [String; 2] {
        FILES.map(|name| {
            read_limited(&self.etc.join(name), 2 * 1024 * 1024)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .unwrap_or_default()
        })
    }

    pub async fn read(&self) -> Firewall {
        let raw = self.files();
        let status = output(
            program(self.binary).args(["status", "verbose"]),
            8,
            1024 * 1024,
        )
        .await;
        let config = fs::read_to_string(self.etc.join("default/ufw")).unwrap_or_default();
        let ipv6 = config
            .lines()
            .find_map(|line| line.trim().strip_prefix("IPV6="))
            .map(|s| s.trim_matches(['\'', '"']));
        let mut fw = Firewall::parse(
            &String::from_utf8_lossy(status.as_deref().unwrap_or_default()),
            ipv6 == Some("yes") && Path::new("/proc/sys/net/ipv6").exists(),
            raw,
        );
        if status.is_err() {
            fw.reason = Some(if Path::new(self.binary).exists() {
                "server.port.status"
            } else {
                "server.port.missing"
            });
        } else if !matches!(ipv6, Some("yes" | "no")) {
            fw.reason = Some("server.port.ipv6");
        } else if fw.active
            && !fs::read_to_string(self.etc.join("ufw/ufw.conf"))
                .is_ok_and(|s| s.lines().any(|line| line.trim() == "ENABLED=yes"))
        {
            fw.reason = Some("server.port.mismatch");
        }
        fw
    }

    pub async fn run(&self, fw: &Firewall, plan: &Plan, trial: Option<&Path>) -> Result<()> {
        if trial.is_some() {
            ensure!(self.read().await == *fw, STALE);
        }
        let mut files = fw.raw.clone();
        let steps = plan.steps(fw)?;
        for step in &steps {
            let rule = step.after.or(step.before).ok_or(UNSAFE)?;
            let family = rule.family;
            let mut args = step.prefix.clone();
            args.extend(rule.args()?);
            // During an edit the second step sees the newly inserted row
            // only after the first command ran. Check the original deletion
            // against its old position when reviewing, then again at commit.
            let mut offset = step.slot;
            if trial.is_none()
                && step.after.is_none()
                && steps[0].prefix.first().is_some_and(|s| s == "insert")
            {
                offset -= 1;
            }
            let out = output(
                program(self.binary).arg("--dry-run").args(&args),
                8,
                3 * 1024 * 1024,
            )
            .await
            .map_err(|e| crate::language::Msg("server.gateway.rule_rejected").because(e))?;
            let text = std::str::from_utf8(&out)?;
            let (_, body) = text.split_once("*filter\n").ok_or(UNSAFE)?;
            let (body, tail) = body.split_once("\nCOMMIT").ok_or(UNSAFE)?;
            ensure!(!tail.contains("*filter"), UNSAFE);
            let predicted = format!("*filter\n{body}\nCOMMIT\n");
            step.verify(&files[family], &predicted, offset)?;
            if let Some(dir) = trial {
                ensure!(self.files() == files, STALE);
                // Persist the narrow expected change before each invocation.
                // A crash between insert and delete must be reversible.
                let expected = dir.join(crate::netchange::EXPECTED[family]);
                write_atomic(&expected, &predicted, 0o600)?;
                ensure!(self.files() == files, STALE);
                output(program(self.binary).args(&args), 12, 128 * 1024)
                    .await
                    .map_err(|e| crate::language::Msg("server.gateway.rule_apply").because(e))?;
                // Dry runs assume fixed rate-limit capabilities. The kernel
                // can produce a different logging/limit footer (notably v6).
                let actual = self.files();
                ensure!(
                    actual[1 - family] == files[1 - family]
                        && sections(&actual[family])? == sections(&predicted)?,
                    crate::language::Msg("server.gateway.ufw_unexpected")
                );
                if actual[family] != predicted {
                    write_atomic(&expected, &actual[family], 0o600)?;
                }
                files = actual;
            }
        }
        if let Some(dir) = trial {
            let refreshed = self.read().await;
            ensure!(
                refreshed.reason.is_none()
                    && refreshed.raw == files
                    && refreshed.default == fw.default
                    && refreshed.ipv6 == fw.ipv6,
                crate::language::Msg("server.gateway.check_ufw")
            );
            if let Some(file) = &plan.receipt {
                let name = file.file_name().and_then(|n| n.to_str()).ok_or(STALE)?;
                ensure!(
                    read_limited(file, 8192)? == read_limited(&dir.join("ufw").join(name), 8192)?,
                    STALE
                );
                write_atomic(&dir.join("removed-receipt"), name, 0o600)?;
                fs::remove_file(file)
                    .map_err(|e| crate::language::Msg("server.gateway.rule_mark").because(e))?;
            }
            write_atomic(&dir.join("ufw-ready"), refreshed.fingerprint()?, 0o600)?;
        }
        Ok(())
    }
}
