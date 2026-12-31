//! Installed history comes from the signed binary. Remote histories always
//! require their own signatures and an exact version and language match.
use super::{Channel, Signature, read_limited};
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use futures_util::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
    sync::LazyLock,
    time::Duration,
};

const MAX_BYTES: u64 = 128 * 1024;
const SOURCES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/release_text.rs"));

#[derive(Deserialize)]
struct HistoryPolicy {
    required: BTreeMap<String, Vec<String>>,
    #[serde(rename = "notesLiterals")]
    literals: Vec<String>,
}

static POLICY: LazyLock<HistoryPolicy> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../i18n/policy.json"))
        .expect("Validated release history policy")
});

fn complete_history(tag: &str) -> bool {
    POLICY
        .required
        .get(tag)
        .is_some_and(|surfaces| surfaces.iter().any(|name| name == "notes"))
}

#[derive(Serialize)]
struct Entry {
    version: String,
    language: &'static str,
    changes: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    translations: BTreeMap<&'static str, Entry>,
}

fn files(language: &str) -> (String, String) {
    let name = if language == "en" {
        "CHANGELOG".to_owned()
    } else {
        format!("CHANGELOG.{language}")
    };
    (format!("{name}.md"), format!("{name}.sig"))
}

pub(super) fn allowed_file(name: &str) -> bool {
    SOURCES.iter().any(|(tag, _)| {
        let (body, signature) = files(tag);
        name == body || name == signature
    })
}

fn parse(source: &str, expected: &'static str) -> Result<Vec<Entry>> {
    ensure!(
        source.len() as u64 <= MAX_BYTES,
        "Release history exceeds the download limit"
    );
    let marker = format!("<!-- arivo-notes-v1 {expected} -->");
    let first = source.lines().next().unwrap_or_default();
    let marked = source.contains("<!-- arivo-notes-");
    let language = if marked {
        ensure!(
            first.starts_with("# ")
                && source.lines().nth(2) == Some(marker.as_str())
                && source.matches("<!-- arivo-notes-").count() == 1,
            "Release history language mismatch"
        );
        expected
    } else {
        // Older signed channels had only the unsuffixed file. Do not assign
        // a language to an arbitrary historical title or an unmarked sidecar.
        ensure!(expected == "en", "Missing release history language");
        if first == "# История версий Arivo" {
            "ru"
        } else {
            "und"
        }
    };
    let mut list = Vec::<Entry>::new();
    let mut versions = BTreeSet::new();
    for line in source.lines() {
        if line.is_empty()
            || line.starts_with("### ")
            || line.starts_with("<a id=\"") && line.ends_with("\"></a>")
        {
            continue;
        }
        if let Some(version) = line.strip_prefix("## v") {
            semver::Version::parse(version)?;
            ensure!(versions.insert(version), "Duplicate release version");
            list.push(Entry {
                version: version.to_owned(),
                language,
                changes: Vec::new(),
                translations: BTreeMap::new(),
            });
        } else if let Some(entry) = list.last_mut() {
            let change = line
                .strip_prefix("- ")
                .context("Unexpected line in release history")?;
            ensure!(
                !change.trim().is_empty()
                    && change.chars().count() <= 360
                    && entry.changes.len() < 24,
                "Invalid release change or too many entries"
            );
            if marked {
                ensure!(
                    change.trim() == change
                        && !entry.changes.iter().any(|other| other == change)
                        && !change.chars().any(|c| {
                            (c.is_control() && c != '\t')
                                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                        }),
                    "Invalid or duplicate release change"
                );
            }
            entry.changes.push(change.to_owned());
        } else {
            ensure!(
                !line.starts_with("##") && !line.starts_with("- "),
                "Missing release heading"
            );
        }
    }
    ensure!(
        !list.is_empty() && list.iter().all(|v| !v.changes.is_empty()),
        "Missing release description"
    );
    Ok(list)
}

// Match the build-time release checker. Numbers include dotted versions and
// optional -rc.N suffixes. Keep multiplicity and allow a different word order.
fn literals(mut text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let digit = |c: char| c.is_ascii_digit();
    while let Some(first) = text.chars().next() {
        let start = text;
        if let Some(item) = POLICY
            .literals
            .iter()
            .filter(|item| !item.is_empty() && text.starts_with(item.as_str()))
            .max_by_key(|item| item.len())
        {
            text = &text[item.len()..];
        } else if first.is_ascii_digit() {
            text = text.trim_start_matches(digit);
            while let Some(rest) = text
                .strip_prefix('.')
                .filter(|rest| rest.starts_with(digit))
            {
                text = rest.trim_start_matches(digit);
            }
            if let Some(rest) = text
                .strip_prefix("-rc.")
                .filter(|rest| rest.starts_with(digit))
            {
                text = rest.trim_start_matches(digit);
            }
        } else {
            text = &text[first.len_utf8()..];
            continue;
        }
        found.push(&start[..start.len() - text.len()]);
    }
    found.sort_unstable();
    found
}

fn attach(original: &mut [Entry], other: Vec<Entry>) {
    let Some(first) = other.first() else {
        return;
    };
    let tag = first.language;
    if tag == "en" || (complete_history(tag) && original.len() != other.len()) {
        return;
    }
    // Advance only through English entries. This accepts ordered subsets for
    // optional languages and rejects unknown, repeated or reordered versions.
    // Validate the entire document before attaching any of its translations.
    let mut remaining = original.iter().enumerate();
    let mut positions = Vec::with_capacity(other.len());
    for translated in &other {
        let Some((index, base)) = remaining.find(|(_, row)| row.version == translated.version)
        else {
            return;
        };
        if base.language != "en"
            || translated.language != tag
            || base.changes.len() != translated.changes.len()
            || base
                .changes
                .iter()
                .zip(&translated.changes)
                .any(|(source, value)| literals(source) != literals(value))
        {
            return;
        }
        positions.push(index);
    }
    for (index, translation) in positions.into_iter().zip(other) {
        original[index].translations.insert(tag, translation);
    }
}

fn unpack(tag: &'static str, bytes: &[u8]) -> Result<Vec<Entry>> {
    let mut markdown = String::new();
    GzDecoder::new(bytes)
        .take(MAX_BYTES + 1)
        .read_to_string(&mut markdown)?;
    parse(&markdown, tag)
}

pub(crate) fn history() -> &'static Value {
    static HISTORY: LazyLock<Value> = LazyLock::new(|| {
        let mut original = SOURCES
            .iter()
            .find(|(t, _)| *t == "en")
            .and_then(|(tag, bytes)| unpack(tag, bytes).ok())
            .unwrap_or_default();
        for (tag, bytes) in SOURCES {
            if *tag != "en"
                && let Ok(rows) = unpack(tag, bytes)
            {
                attach(&mut original, rows);
            }
        }
        json!(original)
    });
    &HISTORY
}

impl Channel {
    async fn signed_history(
        &self,
        tmp: &Path,
        tag: &'static str,
        version: &str,
    ) -> Result<Vec<Entry>> {
        let (body, signature) = files(tag);
        let document = tmp.join(&body);
        let proof = tmp.join(&signature);
        tokio::try_join!(
            self.download(&body, &document, MAX_BYTES),
            self.download(&signature, &proof, 64)
        )?;
        let bytes = read_limited(&document, MAX_BYTES)?;
        self.verified_history(&bytes, &read_limited(&proof, 64)?, tag, version)
    }

    fn verified_history(
        &self,
        bytes: &[u8],
        signature: &[u8],
        tag: &'static str,
        version: &str,
    ) -> Result<Vec<Entry>> {
        self.key
            .verify_strict(bytes, &Signature::from_slice(signature)?)?;
        let entries = parse(std::str::from_utf8(bytes)?, tag)?;
        // A later catalog can contain this version as a historical entry.
        // Its first signed heading must identify the current manifest.
        ensure!(
            entries[0].version == version,
            "Release history version mismatch"
        );
        // Check the complete signed history against English before returning
        // just the offered release. Never search later rows for a match.
        Ok(entries)
    }

    pub(super) async fn release_notes(&self, tmp: &Path, version: &str) -> Result<Value> {
        // One deadline for all optional downloads. A slow translation cannot
        // discard English or extend the update check for each added locale.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        let mut pending =
            stream::iter(SOURCES.iter().map(|(tag, _)| async move {
                (*tag, self.signed_history(tmp, tag, version).await)
            }))
            .buffer_unordered(3);
        let mut ready = BTreeMap::new();
        while let Ok(Some((tag, result))) = tokio::time::timeout_at(deadline, pending.next()).await
        {
            if let Ok(rows) = result {
                ready.insert(tag, rows);
            }
        }
        let mut original = ready
            .remove("en")
            .context("No verified release notes for this version")?;
        for translation in ready.into_values() {
            attach(&mut original, translation);
        }
        Ok(json!(original[0]))
    }
}

#[cfg(test)]
#[path = "../tests/cases/release_notes.rs"]
mod tests;
