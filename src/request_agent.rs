//! A User-Agent is an unverified claim. Simple recognition only emits this
//! fixed vocabulary and a bounded numeric version. Exact header text is
//! optional, owner-only, and limited to familiar HTTP product grammars.
use super::{CLIENTS, Event, claimed};
use crate::language::Msg;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub(super) struct Details {
    kind: String,
    version: String,
    platform: String,
    device: String,
}

pub(super) const PLATFORMS: &[(&str, &str)] = &[
    ("android", "Android"),
    ("iphone", "iOS"),
    ("ipad", "iPadOS"),
    ("windows", "Windows"),
    ("cros", "ChromeOS"),
    ("macintosh", "macOS"),
    ("linux", "Linux"),
    ("freebsd", "FreeBSD"),
];

// Existing Caddy configurations emit these exact tokens. Keep the wire
// vocabulary stable and attach a display label only after validation.
pub(super) const DEVICES: &[(&str, &str)] = &[
    ("ipad", "Планшет"),
    ("tablet", "Планшет"),
    ("iphone", "Телефон"),
    ("mobile", "Мобильное устройство"),
    ("android", "Мобильное устройство"),
    ("windows", "Компьютер"),
    ("macintosh", "Компьютер"),
    ("x11", "Компьютер"),
    ("cros", "Компьютер"),
];

// Keep the spool filter and the second check before storage in sync. Arbitrary
// comments, product ids, URLs, credential assignments and device names do not
// belong in the journal, even if a known browser token appears alongside them.
pub(super) const WORDS: &[&str] = &[
    "windows",
    "nt",
    "win64",
    "wow64",
    "x64",
    "x86",
    "x86_64",
    "aarch64",
    "arm64",
    "linux",
    "android",
    "k",
    "x11",
    "ubuntu",
    "fedora",
    "macintosh",
    "intel",
    "mac",
    "os",
    "x",
    "cpu",
    "iphone",
    "ipad",
    "like",
    "khtml",
    "gecko",
    "mobile",
    "tablet",
    "compatible",
    "cros",
    "wv",
];
pub(super) const EXTRA_PRODUCTS: &[&str] = &["mozilla", "applewebkit", "gecko", "version"];

fn number(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 24
        && (value.ends_with(".0.0.0") || value.parse::<std::net::Ipv4Addr>().is_err())
        && value.split(['.', '_']).count() <= 5
        && value
            .split(['.', '_'])
            .all(|n| !n.is_empty() && n.len() <= 6 && n.bytes().all(|b| b.is_ascii_digit()))
}

fn allowed(raw: &str) -> bool {
    if raw.is_empty()
        || raw.len() > 512
        || !raw.is_ascii()
        || raw.bytes().any(|b| b.is_ascii_control())
    {
        return false;
    }
    let lower = raw.to_ascii_lowercase();
    let mut previous = "";
    let mut product = false;
    for part in lower.split_ascii_whitespace() {
        let term = part.trim_matches(['(', ')', ';', ',']);
        if let Some((name, version)) = term.split_once('/') {
            let client = CLIENTS
                .iter()
                .any(|(token, _)| token.trim_end_matches('/') == name);
            if !(client || EXTRA_PRODUCTS.contains(&name) || name == "mobile")
                || !(number(version)
                    || (name == "gecko" && version == "20100101")
                    || (name == "mobile" && version == "15e148"))
            {
                return false;
            }
            product |= client;
        } else if !(WORDS.contains(&term)
            || (matches!(previous, "os" | "x" | "nt" | "android" | "x86_64") && number(term))
            || term.strip_prefix("rv:").is_some_and(number))
        {
            return false;
        }
        previous = term;
    }
    product
}

fn kind(name: &str) -> (Msg, bool) {
    match name {
        "Chrome"
        | "Chromium"
        | "Firefox"
        | "Safari"
        | "Edge"
        | "Opera"
        | "Samsung Internet"
        | "Vivaldi"
        | "Яндекс Браузер" => (Msg("server.request.browser"), true),
        "curl" | "Wget" | "OkHttp" | "Go-HTTP-Client" | "python-requests" | "Python-urllib"
        | "python-httpx" | "aiohttp" | "Postman" | "WhatsApp" | "HeadlessChrome" => {
            (Msg("server.request.program"), false)
        }
        "Uptime-Kuma" | "UptimeRobot" | "Prometheus" | "kube-probe" => {
            (Msg("server.request.monitor"), false)
        }
        _ => (Msg("server.request.bot"), false),
    }
}

impl Event {
    pub(super) fn set_claims(&mut self, version: &str, platform: &str, device: &str) {
        if self.user_agent.is_empty() || self.labels.contains_key("user_agent") {
            return;
        }
        let (class, browser) = kind(&self.user_agent);
        // Keep the v1 recognition token for stored searches and filtering.
        if self.user_agent == "Яндекс Браузер" {
            self.label("user_agent", Msg("server.request.yandex"));
        }
        let device = if browser {
            match device {
                "Планшет" => Some(Msg("server.request.tablet")),
                "Телефон" => Some(Msg("server.request.phone")),
                "Мобильное устройство" => Some(Msg("server.request.mobile")),
                "Компьютер" => Some(Msg("server.request.computer")),
                _ => None,
            }
        } else {
            None
        };
        let device = device
            .map(|msg| self.label("device", msg))
            .unwrap_or_default();
        self.agent_details = Some(Details {
            kind: self.label("kind", class),
            version: if number(version) {
                version.into()
            } else {
                String::new()
            },
            platform: PLATFORMS
                .iter()
                .find(|(_, label)| *label == platform)
                .map_or_else(String::new, |(_, label)| (*label).into()),
            device,
        });
    }

    pub(super) fn clear_header(&mut self) {
        self.user_agent_raw.clear();
        self.user_agent_hidden = false;
    }

    pub(super) fn check_header(&mut self, raw: &str) {
        self.clear_header();
        if allowed(raw) {
            self.user_agent_raw = raw.into();
        } else {
            self.user_agent_hidden = !raw.is_empty();
        }
    }

    pub(super) fn read_agent(&mut self, raw: &str, keep_header: bool) {
        match claimed(raw) {
            Some(client) => self.user_agent = client.into(),
            None => self.unknown_client(),
        }
        if self.user_agent.is_empty() {
            return;
        }
        let text = raw
            .chars()
            .take(768)
            .collect::<String>()
            .to_ascii_lowercase();
        let marker = if self.user_agent == "Safari" {
            "version"
        } else {
            CLIENTS
                .iter()
                .find(|(m, label)| *label == self.user_agent && text.contains(m))
                .map_or("", |(m, _)| m.trim_end_matches('/'))
        };
        let version = text
            .split_once(marker)
            .and_then(|(_, part)| part.strip_prefix('/'))
            .and_then(|v| v.split([' ', ')', ';', ',']).next())
            .unwrap_or_default();
        let pick = |map: &[(&str, &'static str)]| {
            map.iter()
                .find(|(token, _)| text.contains(token))
                .map_or("", |(_, label)| *label)
        };
        self.set_claims(version, pick(PLATFORMS), pick(DEVICES));
        if keep_header {
            self.check_header(raw);
        }
    }

    pub(super) fn limit_agent(&mut self, labels: bool, raw: bool) {
        if !labels {
            self.user_agent.clear();
            self.agent_details = None;
            for key in ["user_agent", "device", "kind"] {
                self.labels.remove(key);
            }
        }
        if !labels || !raw {
            self.clear_header();
        } else if !self.user_agent_raw.is_empty() && !allowed(&self.user_agent_raw) {
            self.user_agent_raw.clear();
            self.user_agent_hidden = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn recognized_browser_uses_its_stored_search_token_in_every_language() {
        let mut item = Event::default();
        item.read_agent("YaBrowser/26.10.1", false);
        assert!(item.user_agent_raw.is_empty());
        assert_eq!(item.agent_details.as_ref().unwrap().version, "26.10.1");
        for (tag, expected) in [
            ("en", "Yandex Browser"),
            ("de", "Yandex Browser"),
            ("ru", "Яндекс Браузер"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let mut reply = serde_json::json!({"items":[item]});
                    super::super::present("access-log", &mut reply);
                    assert_eq!(reply["items"][0]["display"]["user_agent"], expected);
                    assert_eq!(reply["items"][0]["user_agent"], "Яндекс Браузер");
                })
                .await;
        }
        item.limit_agent(false, false);
        assert!(
            item.user_agent.is_empty()
                && item.agent_details.is_none()
                && !item.labels.contains_key("user_agent")
        );
    }

    #[tokio::test]
    async fn unknown_clients_have_a_localized_category_without_their_header() {
        let mut item = Event::default();
        item.read_agent("PrivateDevice/9.1", true);
        assert!(item.user_agent_hidden);
        assert!(item.user_agent_raw.is_empty());
        assert!(item.agent_details.is_none());
        let original = serde_json::json!(item);
        assert_eq!(original["labels"]["user_agent"], "server.request.other");
        assert!(!original.to_string().contains("PrivateDevice"));
        for (tag, expected) in [
            ("en", "Other client"),
            ("ru", "Другой клиент"),
            ("de", "Anderer Client"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let mut reply = serde_json::json!({"items":[original]});
                    super::super::present("access-log", &mut reply);
                    assert_eq!(reply["items"][0]["display"]["user_agent"], expected);
                    assert_eq!(reply["items"][0]["user_agent"], "Other client");
                })
                .await;
        }
        item.limit_agent(false, false);
        assert!(item.user_agent.is_empty() && !item.labels.contains_key("user_agent"));
        assert!(!item.user_agent_hidden);
    }

    #[test]
    fn only_a_bounded_product_string_can_reach_owner_history() {
        for (raw, name, version, platform, device) in [
            (
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
                "Chrome",
                "131.0.0.0",
                "Windows",
                "Computer",
            ),
            (
                "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 Chrome/130.0.0.0 Mobile Safari/537.36 EdgA/130.4",
                "Edge",
                "130.4",
                "Android",
                "Mobile device",
            ),
            (
                "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 Version/17.4 Mobile/15E148 Safari/604.1",
                "Safari",
                "17.4",
                "iOS",
                "Phone",
            ),
            (
                "Mozilla/5.0 (X11; Linux x86_64; rv:108.0) Gecko/20100101 Firefox/108.0",
                "Firefox",
                "108.0",
                "Linux",
                "Computer",
            ),
            ("Googlebot/2.1", "Googlebot", "2.1", "", ""),
            ("curl/8.4.0", "curl", "8.4.0", "", ""),
        ] {
            let mut item = Event::default();
            item.read_agent(raw, true);
            assert_eq!(item.user_agent, name);
            let d = item.agent_details.as_ref().unwrap();
            assert_eq!(d.version, version);
            assert_eq!(d.platform, platform);
            assert_eq!(d.device, device);
            assert_eq!(item.user_agent_raw, raw);
        }
        for raw in [
            "curl/7.1 token=secret",
            "Chrome/111 (+http://test.invalid)",
            "Googlebot/2.1 user@example.org",
            "Chrome/109 (my-private-device)",
            "curl/8.2 Bearer abcdef",
            "curl/8.2\r\nX-Private: true",
            "curl/8.2 <img>",
            "curl/192.168.1.1",
            &format!("curl/1.1 {}", "windows ".repeat(80)),
        ] {
            let mut item = Event::default();
            item.read_agent(raw, true);
            assert!(item.user_agent_hidden);
            assert!(item.user_agent_raw.is_empty());
            assert!(!serde_json::to_string(&item).unwrap().contains(raw));
        }
    }
}
