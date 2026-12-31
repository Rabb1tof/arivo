//! Presentation companions for the redacted launch summary. The wire text is
//! already part of old agents' approval fingerprints. Its fixed vocabulary must
//! not follow a translation edit or a viewer's preference.
use crate::language::{Msg, Text};
use serde_json::{Value, json};

use std::{collections::BTreeMap, sync::LazyLock};

static V1: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("deployment_review_v1.json"))
        .expect("Deployment v1 approval format")
});

fn wire(text: &Text) -> Option<String> {
    let mut pattern = V1.get(text.key)?.as_str();
    let mut result = String::new();
    while let Some((prefix, rest)) = pattern.split_once('{') {
        let (name, suffix) = rest.split_once('}')?;
        let argument = text.args.get(name)?.as_str()?;
        result.push_str(prefix);
        if name == "services" {
            // A stable pull policy ID in the public caption replaces this
            // historical annotation. Never inspect a rendered string to
            // decide which image to pull.
            result.push_str(&argument.replace(" (pull_policy: always)", " (обновлять всегда)"));
        } else {
            result.push_str(argument);
        }
        pattern = suffix;
    }
    result.push_str(pattern);
    Some(result)
}

#[derive(Clone)]
pub(crate) struct Line {
    pub source: String,
    parts: Vec<Text>,
}

impl From<String> for Line {
    fn from(source: String) -> Self {
        Self {
            source,
            parts: Vec::new(),
        }
    }
}

impl From<&str> for Line {
    fn from(source: &str) -> Self {
        source.to_owned().into()
    }
}

impl From<Msg> for Line {
    fn from(message: Msg) -> Self {
        Self::new(message.presentation())
    }
}

impl Line {
    pub fn new(message: Text) -> Self {
        Self {
            source: wire(&message).expect("fixed deployment wire format"),
            parts: vec![message],
        }
    }

    pub fn join(items: impl IntoIterator<Item = Self>, separator: &str) -> Self {
        // Long, literal domain lists can exceed the 4 KiB per-message bound.
        // Split only at valid UTF-8 boundaries and keep every public byte.
        let append = |parts: &mut Vec<Text>, mut value: &str| {
            while !value.is_empty() {
                let (head, rest) = value.split_at(value.floor_char_boundary(4096));
                parts.push(Text::literal(head));
                value = rest;
            }
        };
        let mut source = String::new();
        let mut parts = Vec::new();
        let mut literal = String::new();
        for (i, item) in items.into_iter().enumerate() {
            if i > 0 {
                source.push_str(separator);
                literal.push_str(separator);
            }
            source.push_str(&item.source);
            if item.parts.is_empty() {
                literal.push_str(&item.source);
            } else {
                if !literal.is_empty() {
                    append(&mut parts, &literal);
                    literal.clear();
                }
                parts.extend(item.parts);
            }
        }
        if !parts.is_empty() && !literal.is_empty() {
            append(&mut parts, &literal);
        }
        Self { source, parts }
    }

    pub fn save(&self, labels: &mut Value, field: &str) {
        if !self.parts.is_empty() {
            labels[field] = json!(self.parts);
        }
    }

    // Reconstruct the public legacy text before accepting any peer label.
    // Unknown keys, injected arguments and partial lists cannot replace what
    // the owner actually reviewed. This check is never used for authorization.
    pub fn checked(source: &str, metadata: &Value) -> Option<Self> {
        let values = metadata.as_array()?;
        if values.is_empty() || values.len() > source.len() || values.len() > 1024 {
            return None;
        }
        let mut rest = source;
        let mut parts = Vec::new();
        for value in values {
            let text = Text::from_server(value)?;
            let original = wire(&text)?;
            if original.is_empty() {
                return None;
            }
            rest = rest.strip_prefix(&original)?;
            parts.push(text);
        }
        rest.is_empty().then(|| Self {
            source: source.into(),
            parts,
        })
    }

    pub fn display(&self, row: &mut Value, field: &str) {
        row[field] = json!(
            self.parts
                .iter()
                .map(ToString::to_string)
                .collect::<String>()
        );
        self.save(&mut row["parts"], field);
    }
}

fn display_field(row: &mut Value, field: &str, source: &str, labels: &Value) {
    if let Some(line) = Line::checked(source, &labels[field]) {
        line.display(row, field);
    } else if field == "name" || labels.get(field).is_some() {
        let original = Text::original(source);
        row[field] = json!(original.to_string());
        row["labels"][field] = json!(original);
    }
}

pub(crate) fn present(reply: &mut Value) {
    let Some(fields) = reply.as_object_mut() else {
        return;
    };
    let labels = fields.remove("deployment_labels").unwrap_or_default();
    fields.remove("deployment_display");
    let mut display = json!({});
    if let Some(summary) = reply["deployment_review"].as_object() {
        for (name, value) in summary {
            let Some(source) = value.as_str() else {
                continue;
            };
            let visible = &mut display[name];
            display_field(visible, "name", name, &labels[name]);
            display_field(visible, "value", source, &labels[name]);
        }
    }
    if let Some(items) = reply["launch_plan"]["items"].as_array() {
        for item in items {
            let Some(name) = item["field"].as_str() else {
                continue;
            };
            let visible = &mut display[name];
            display_field(visible, "name", name, &labels[name]);
            if item["effect"] == "variable" || item["field_id"] == "variable" {
                continue;
            }
            for field in ["before", "after"] {
                if let Some(source) = item[field].as_str() {
                    display_field(visible, field, source, &labels[name]);
                }
            }
        }
    }
    if display.as_object().is_some_and(|o| !o.is_empty()) {
        reply["deployment_display"] = display;
    }
}
