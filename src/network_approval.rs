//! Compatibility with the original network confirmation format. The v1 digest
//! included exact prose, sort order and punctuation. This frozen projection
//! is used only to reproduce approval bytes, never to display a translation
//! or decide which rules to edit. New labels are added after hashing.
use crate::language::{Msg, Text};
use anyhow::Result;
use serde_json::Value;
use std::{collections::BTreeMap, sync::LazyLock};

static V1: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("network_review_v1.json"))
        .expect("Network v1 approval format")
});

fn part(key: &str, args: &Value, depth: u8) -> Option<String> {
    if depth == 0 {
        return None;
    }
    let mut pattern = V1.get(key)?.as_str();
    let mut out = String::new();
    while let Some((prefix, rest)) = pattern.split_once('{') {
        let (name, suffix) = rest.split_once('}')?;
        let value = args.get(name)?;
        out.push_str(prefix);
        if let Some(text) = value.as_str() {
            out.push_str(text);
        } else {
            out.push_str(&part(value["key"].as_str()?, &value["args"], depth - 1)?);
        }
        pattern = suffix;
    }
    out.push_str(pattern);
    Some(out)
}

pub(crate) fn bytes(message: &Text) -> Result<String> {
    // This blocker only exists on nodes with v4 routing state. No prior
    // controller can have a pending approval containing it.
    if message.key == "server.node_routes.switch" {
        return Ok(message.key.to_string());
    }
    Ok(part(message.key, &message.args, 4).ok_or(Msg("server.gateway.rule"))?)
}

pub(crate) fn ordered(messages: impl IntoIterator<Item = Text>) -> Result<BTreeMap<String, Text>> {
    messages
        .into_iter()
        .map(|message| Ok((bytes(&message)?, message)))
        .collect()
}
