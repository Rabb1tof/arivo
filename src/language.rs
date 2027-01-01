//! Immutable, offline catalogs. Pass one selection to the complete operation.
//! The catalog cache has one slot per built language and message group.
use flate2::read::GzDecoder;
use icu_decimal::{DecimalFormatter, input::Decimal};
use icu_locale_core::Locale;
use icu_plurals::{PluralCategory, PluralRules};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{
    LazyLock, OnceLock,
    atomic::{AtomicU64, Ordering},
};

pub const VERSION: &str = env!("ARIVO_CATALOG_VERSION");

#[derive(Deserialize)]
struct Entry {
    tag: String,
    #[serde(rename = "nativeName")]
    native_name: String,
    #[serde(default)]
    aliases: Vec<String>,
    parent: Option<String>,
    surfaces: Vec<String>,
    #[serde(skip)]
    groups: BTreeMap<String, OnceLock<Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Registry {
    default_locale: String,
    locales: Vec<Entry>,
    surfaces: BTreeMap<String, Vec<String>>,
}

static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
    let mut registry: Registry = serde_json::from_str(include_str!("../i18n/registry.json"))
        .expect("validated locale registry");
    for locale in &mut registry.locales {
        for surface in &locale.surfaces {
            for group in &registry.surfaces[surface] {
                locale.groups.entry(group.clone()).or_default();
            }
        }
    }
    registry
});
static CONTRACTS: LazyLock<Value> = LazyLock::new(|| asset("contracts.json"));
static MISSING: AtomicU64 = AtomicU64::new(0);

fn asset(path: &str) -> Value {
    let path = format!("i18n/{VERSION}/{path}");
    let Some((_, true, bytes)) = crate::api::asset(&path) else {
        return Value::Null;
    };
    serde_json::from_reader(GzDecoder::new(bytes)).unwrap_or_default()
}

fn entry(tag: &str) -> Option<&'static Entry> {
    if tag.is_empty() || tag.len() > 32 || !tag.is_ascii() {
        return None;
    }
    let normalized = tag.replace('_', "-");
    REGISTRY.locales.iter().find(|e| {
        e.tag.eq_ignore_ascii_case(&normalized)
            || e.aliases
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&normalized))
    })
}

fn supports(e: &Entry, surface: &str) -> bool {
    e.surfaces.iter().any(|s| s == surface)
}

pub fn available(surface: &str) -> Vec<&'static str> {
    REGISTRY
        .locales
        .iter()
        .filter(|e| supports(e, surface))
        .map(|e| e.tag.as_str())
        .collect()
}

pub fn choice(surface: &str, tag: &str) -> Option<&'static str> {
    entry(tag)
        .filter(|e| supports(e, surface))
        .map(|e| e.tag.as_str())
}

/// A fixed catalog entry with no arguments. Errors keep their identity
/// until displayed. A fallible context can therefore be created on a
/// worker thread and rendered on the caller's task.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Msg(pub &'static str);

impl Msg {
    /// Recover only a literal server message with no arguments.
    pub(crate) fn known(key: &str) -> Option<Self> {
        if key.len() > 160 || !key.starts_with("server.") {
            return None;
        }
        let (known, raw) = group(english(), "server")?
            .as_object()?
            .get_key_value(key)?;
        (raw.is_string() && CONTRACTS[key].get("args").is_none()).then_some(Self(known))
    }

    pub fn english(self) -> String {
        self.presentation().render(resolve("panel", "en"))
    }

    pub fn presentation(self) -> Text {
        Text {
            key: self.0,
            args: json!({}),
        }
    }
}

impl std::fmt::Display for Msg {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.presentation().render(current()))
    }
}

impl std::error::Error for Msg {}

// JSON schemas and human-readable summaries keep their string fields.
// Only explicit presentation metadata contains the message identity.
impl serde::Serialize for Msg {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// First-party presentation data. Only explicitly selected arguments may be
/// recorded. Targets, authorization and delivery identity remain independent.
#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct Text {
    pub key: &'static str,
    pub args: Value,
}

impl From<Msg> for Text {
    fn from(message: Msg) -> Self {
        message.presentation()
    }
}

impl Text {
    pub fn literal(value: impl Into<String>) -> Self {
        Self {
            key: "server.value.literal",
            args: json!({"value":value.into()}),
        }
    }

    /// Join short, ordered lists without flattening any member to a viewer's
    /// locale. Up to 27 leaves use three levels, leaving one for a sentence.
    /// Callers with nested leaves must budget their levels separately.
    pub(crate) fn list(items: &[Self]) -> Option<Self> {
        match items {
            [one] => Some(one.clone()),
            [a, b] => Some(Self {
                key: "server.list.pair",
                args: json!({"a":a,"b":b}),
            }),
            [a, b, c] => Some(Self {
                key: "server.list.triple",
                args: json!({"a":a,"b":b,"c":c}),
            }),
            more if (4..=27).contains(&more.len()) => {
                let groups = more.chunks(3).map(Self::list).collect::<Option<Vec<_>>>()?;
                Self::list(&groups)
            }
            _ => None,
        }
    }

    pub fn original(text: impl Into<String>) -> Self {
        Self {
            key: "server.detail.original",
            args: json!({"text":text.into()}),
        }
    }

    pub fn english(&self) -> String {
        self.render(resolve("panel", "en"))
    }

    pub fn render(&self, language: Language) -> String {
        language.format(self.key, &self.args)
    }

    // Never allocate or leak a permanent key supplied by a peer. Recover
    // the reference from this build's validated English catalog only.
    pub(crate) fn from_server(value: &Value) -> Option<Self> {
        if value.as_object()?.len() != 2 {
            return None;
        }
        let key = value.get("key")?.as_str()?;
        if key.len() > 160 || !key.starts_with("server.") {
            return None;
        }
        let en = english();
        let data = group(en, "server")?.as_object()?;
        let (known, raw) = data.get_key_value(key)?;
        let args = value.get("args")?;
        let rendered = render(en, raw, &CONTRACTS[key], args, DEPTH)?;
        if rendered.len() > 4096 {
            return None;
        }
        Some(Self {
            key: known,
            args: args.clone(),
        })
    }
}

/// Companion fields for durable, human-readable records. Older installations
/// keep reading the source strings. Neither the reader nor labels decide actions.
#[derive(Clone, Default, serde::Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Labels(BTreeMap<String, Value>);
impl Labels {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn get(&self, field: &str) -> Option<Text> {
        self.0.get(field).and_then(Text::from_server)
    }
    pub fn set(&mut self, field: &str, text: impl Into<Text>) -> String {
        let text = text.into();
        self.0.insert(field.into(), json!(text));
        text.english()
    }
    pub fn read(&self, field: &str, original: &str) -> Text {
        self.get(field).unwrap_or_else(|| Text::original(original))
    }
    pub fn show(&self, mut row: Value, fields: &[&str]) -> Value {
        for &field in fields {
            if let Some(raw) = row[field].as_str().filter(|v| !v.is_empty()) {
                let text = self.read(field, raw);
                row[field] = json!(text.to_string());
                row["labels"][field] = json!(text);
            }
        }
        row
    }
}

impl std::fmt::Display for Text {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(&self.render(current()))
    }
}

impl std::error::Error for Text {}

#[derive(Clone, Copy)]
pub struct Language {
    locale: &'static Entry,
    groups: &'static [String],
    pub reason: &'static str,
}

// Request state belongs to this task. A spawned worker starts in English
// unless the caller deliberately passes a presentation language to it.
tokio::task_local! { static ACTIVE: std::cell::Cell<Language>; }

pub(crate) fn current() -> Language {
    ACTIVE
        .try_with(std::cell::Cell::get)
        .unwrap_or_else(|_| resolve("panel", ""))
}

pub(crate) fn use_profile(tag: &str) {
    // Older panel clients send no explicit language. This only changes the
    // presentation of this request after its account has been verified.
    let _ = ACTIVE.try_with(|active| active.set(resolve("panel", tag)));
}

impl Language {
    pub(crate) async fn scope<T>(self, work: impl Future<Output = T>) -> T {
        ACTIVE.scope(std::cell::Cell::new(self), work).await
    }
}

fn english() -> &'static Entry {
    entry(&REGISTRY.default_locale).expect("validated English fallback")
}

pub fn resolve(surface: &str, preference: &str) -> Language {
    let groups = REGISTRY
        .surfaces
        .get(surface)
        .map_or(&[][..], Vec::as_slice);
    let mut candidate = entry(preference);
    let mut reason = "selected";
    for _ in 0..REGISTRY.locales.len() {
        let Some(locale) = candidate else { break };
        if supports(locale, surface) {
            return Language {
                locale,
                groups,
                reason,
            };
        }
        candidate = locale.parent.as_deref().and_then(entry);
        reason = "parent";
    }
    Language {
        locale: english(),
        groups,
        reason: if preference.is_empty() {
            "default"
        } else {
            "unsupported"
        },
    }
}

fn group(locale: &'static Entry, name: &str) -> Option<&'static Value> {
    let slot = locale.groups.get(name)?;
    Some(slot.get_or_init(|| asset(&format!("locales/{}/{name}.json", locale.tag))))
}

fn lookup(locale: &'static Entry, groups: &[String], key: &str) -> Option<&'static Value> {
    // Server errors do not need to inflate the complete browser catalog.
    if key.starts_with("server.") && groups.iter().any(|name| name == "server") {
        return group(locale, "server")?.get(key);
    }
    for name in groups {
        if let Some(item) = group(locale, name).and_then(|messages| messages.get(key)) {
            return Some(item);
        }
    }
    None
}

fn category(value: PluralCategory) -> &'static str {
    match value {
        PluralCategory::Zero => "zero",
        PluralCategory::One => "one",
        PluralCategory::Two => "two",
        PluralCategory::Few => "few",
        PluralCategory::Many => "many",
        PluralCategory::Other => "other",
    }
}

struct Formatters {
    decimal: DecimalFormatter,
    plurals: PluralRules,
}
impl Formatters {
    fn new(tag: &str) -> Option<Self> {
        let id = tag.parse::<Locale>().ok()?;
        Some(Self {
            decimal: DecimalFormatter::try_new((&id).into(), Default::default()).ok()?,
            plurals: PluralRules::try_new_cardinal(id.into()).ok()?,
        })
    }
}

thread_local! {
    // The provider owns thread-local data. Keys are limited to registered tags.
    static FORMATS: std::cell::RefCell<BTreeMap<&'static str, Option<Formatters>>> =
        const { std::cell::RefCell::new(BTreeMap::new()) };
}

fn numeric(locale: &'static Entry, value: &Value, integer: bool) -> Option<(String, &'static str)> {
    let number = value.as_f64()?;
    if number.abs() > 9_007_199_254_740_991.0 || (integer && number.fract() != 0.0) {
        return None;
    }
    let mut decimal = number.to_string().parse::<Decimal>().ok()?;
    // Match Intl.NumberFormat and Intl.PluralRules at the same precision.
    decimal.round_with_mode(
        -3,
        fixed_decimal::SignedRoundingMode::Unsigned(
            fixed_decimal::UnsignedRoundingMode::HalfExpand,
        ),
    );
    decimal.trim_end();
    FORMATS.with_borrow_mut(|cache| {
        let formatter = cache
            .entry(&locale.tag)
            .or_insert_with(|| Formatters::new(&locale.tag))
            .as_ref()?;
        Some((
            formatter.decimal.format(&decimal).to_string(),
            category(formatter.plurals.category_for(&decimal)),
        ))
    })
}

// Allow a small number of public, structured causes. The same limit
// applies to replies from older nodes and to browser formatting.
const DEPTH: u8 = 4;
fn render(
    locale: &'static Entry,
    raw: &Value,
    spec: &Value,
    args: &Value,
    depth: u8,
) -> Option<String> {
    let expected = spec.get("args").and_then(Value::as_object);
    let supplied = args.as_object()?;
    if supplied.len() != expected.map_or(0, |map| map.len()) {
        return None;
    }
    if expected.is_none() {
        return raw.as_str().map(str::to_owned);
    }
    let mut formatted = BTreeMap::new();
    let mut variant = None;
    for (name, kind) in expected? {
        let value = supplied.get(name)?;
        let text = match kind.as_str()? {
            "text" => value.as_str()?.to_owned(),
            "message" if depth > 0 && value.as_object()?.len() == 2 => {
                let key = value.get("key")?.as_str()?;
                if !key.starts_with("server.") || key.len() > 160 {
                    return None;
                }
                let args = value.get("args")?;
                let (locale, entry) = if let Some(row) = group(locale, "server")?.get(key) {
                    (locale, row)
                } else {
                    (english(), group(english(), "server")?.get(key)?)
                };
                render(locale, entry, &CONTRACTS[key], args, depth - 1)?
            }
            kind @ ("number" | "integer") => {
                let (text, branch) = numeric(locale, value, kind == "integer")?;
                if spec["plural"].as_str() == Some(name) {
                    variant = Some(branch);
                }
                text
            }
            _ => return None,
        };
        formatted.insert(name.as_str(), text);
    }
    let mut pattern = match variant {
        Some(variant) => raw.get(variant)?.as_str()?,
        None => raw.as_str()?,
    };
    // Visit only the original pattern. Values may themselves contain braces.
    let mut result = String::new();
    while let Some((prefix, rest)) = pattern.split_once('{') {
        let (name, suffix) = rest.split_once('}')?;
        result.push_str(prefix);
        result.push_str(formatted.get(name)?);
        pattern = suffix;
    }
    result.push_str(pattern);
    Some(result)
}

impl Language {
    pub fn native_name(self) -> &'static str {
        &self.locale.native_name
    }

    pub fn tag(self) -> &'static str {
        &self.locale.tag
    }

    pub fn format(self, key: &str, args: &Value) -> String {
        let spec = &CONTRACTS[key];
        for locale in [self.locale, english()] {
            if let Some(text) = lookup(locale, self.groups, key)
                .and_then(|raw| render(locale, raw, spec, args, DEPTH))
            {
                return text;
            }
            MISSING.fetch_add(1, Ordering::Relaxed);
            if locale.tag == REGISTRY.default_locale {
                break;
            }
        }
        let code = format!("L-{}", &crate::util::digest(key)[..8]);
        let safe = "status.cannot_display";
        lookup(self.locale, self.groups, safe)
            .and_then(|raw| {
                render(
                    self.locale,
                    raw,
                    &CONTRACTS[safe],
                    &json!({"code":code}),
                    DEPTH,
                )
            })
            .unwrap_or_else(|| format!("Message unavailable. Support code {code}."))
    }
}

#[cfg(test)]
#[path = "../tests/cases/language.rs"]
mod tests;
