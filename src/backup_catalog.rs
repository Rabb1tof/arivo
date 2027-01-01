//! Read the restic snapshot array without retaining paths, summaries or
//! unrelated metadata. Never use a prefix of a failed or oversized listing.
use super::*;
use serde::de::{Error as _, SeqAccess, Visitor};
use std::{
    io::{BufReader, Seek},
    process::Stdio,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ENTRIES: usize = 200_000;
const TOO_LARGE: crate::language::Msg = crate::language::Msg("server.backup.too_large_catalog");

#[derive(Deserialize)]
struct Entry {
    id: String,
    hostname: String,
    #[serde(rename = "tags", deserialize_with = "owner")]
    owner: String,
}

// Keep only the workload tag. Do not allocate a Vec for an untrusted
// number of extra tags in a single snapshot.
fn owner<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    struct Tags;
    impl<'de> Visitor<'de> for Tags {
        type Value = String;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Arivo snapshot tags")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<String, A::Error> {
            let mut found = None;
            let mut arivo = false;
            while let Some(tag) = seq.next_element::<String>()? {
                if tag == TAG {
                    arivo = true;
                } else if tag
                    .strip_prefix("arivo-")
                    .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
                    && found.replace(tag).is_some()
                {
                    return Err(A::Error::custom("ambiguous snapshot owner"));
                }
            }
            found
                .filter(|_| arivo)
                .ok_or_else(|| A::Error::custom("missing instance tag"))
        }
    }
    deserializer.deserialize_seq(Tags)
}

struct Records<'a> {
    namespace: &'a str,
    limit: usize,
    exceeded: &'a mut bool,
}

impl<'de> Visitor<'de> for Records<'_> {
    type Value = BTreeMap<String, String>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("restic snapshot list")
    }

    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut snapshots = BTreeMap::new();
        while let Some(entry) = seq.next_element::<Entry>()? {
            if snapshots.len() >= self.limit {
                *self.exceeded = true;
                return Err(A::Error::custom("snapshot limit exceeded"));
            }
            if !valid_hash(&entry.id) || entry.hostname != self.namespace {
                return Err(A::Error::custom(
                    "snapshot identifier or repository mismatch",
                ));
            }
            if snapshots.insert(entry.id, entry.owner).is_some() {
                return Err(A::Error::custom("duplicate snapshot identifier"));
            }
        }
        Ok(snapshots)
    }
}

fn decode(mut file: fs::File, namespace: &str, limit: usize) -> Result<BTreeMap<String, String>> {
    file.rewind()?;
    let mut json = serde_json::Deserializer::from_reader(BufReader::new(file));
    // The parser owns the size verdict. No renderer or provider message
    // can signal that a listing exceeded the configured limit.
    let mut exceeded = false;
    let rows = serde::Deserializer::deserialize_seq(
        &mut json,
        Records {
            namespace,
            limit,
            exceeded: &mut exceeded,
        },
    )
    .and_then(|rows| json.end().map(|()| rows));
    rows.map_err(|_| {
        // Never echo provider-controlled paths or strings into a public reply.
        if exceeded {
            anyhow::anyhow!(TOO_LARGE)
        } else {
            anyhow::anyhow!(crate::language::Msg("server.backup.catalog"))
        }
    })
}

pub(super) async fn list(
    cmd: &mut Command,
    dir: &Path,
    namespace: &str,
) -> Result<BTreeMap<String, String>> {
    read_bounded(cmd, dir, namespace, MAX_BYTES).await
}

async fn read_bounded(
    cmd: &mut Command,
    dir: &Path,
    namespace: &str,
    limit: u64,
) -> Result<BTreeMap<String, String>> {
    // Keep only a fixed-size copy buffer in the async process. The anonymous
    // file is private, unlinked, and bounded even for a broken provider.
    let mut out = tokio::fs::File::from_std(tempfile::tempfile_in(dir)?);
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| crate::language::Msg("server.backup.start").because(e))?;
    let stdout = child
        .stdout
        .take()
        .ok_or(crate::language::Msg("server.backup.response"))?;
    let namespace = namespace.to_owned();
    tokio::time::timeout(Duration::from_secs(120), async {
        let bytes = tokio::io::copy(&mut stdout.take(limit + 1), &mut out).await?;
        ensure!(bytes <= limit, TOO_LARGE);
        ensure!(
            child.wait().await?.success(),
            crate::language::Msg("server.backup.open")
        );
        out.flush().await?;
        let file = out.into_std().await;
        tokio::task::spawn_blocking(move || decode(file, &namespace, MAX_ENTRIES)).await?
    })
    .await
    .map_err(|e| crate::language::Msg("server.backup.catalog_timeout").because(e))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn only_a_complete_successful_catalog_may_advance_the_index() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("listing");
        let owner = runtime::workload_id("site:prod");
        let entry = json!({"id":"a".repeat(64),"hostname":"sandbox","tags":[TAG,owner]});
        let read = |limit| {
            let mut cmd = program("/usr/bin/cat");
            cmd.arg(&path);
            let dir = tmp.path();
            async move { read_bounded(&mut cmd, dir, "sandbox", limit).await }
        };
        let single = json!([entry]).to_string();
        fs::write(&path, &single)?;
        assert_eq!(read(single.len() as u64).await?.len(), 1);
        let bytes = read(single.len() as u64 - 1).await.unwrap_err();
        let count = decode(fs::File::open(&path)?, "sandbox", 0).unwrap_err();
        for tag in ["en", "ru", "de"] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    for error in [&bytes, &count] {
                        assert_eq!(
                            crate::problem::presentation(error).unwrap().key,
                            "server.backup.too_large_catalog"
                        );
                        assert_eq!(error.to_string(), TOO_LARGE.to_string());
                        assert!(error.to_string().contains("128"));
                    }
                })
                .await;
        }
        let mut no_tag = entry.clone();
        no_tag["tags"] = json!([owner]);
        let mut wrong_host = entry.clone();
        wrong_host["hostname"] = json!("foreign");
        let mut wrong_hash = entry.clone();
        wrong_hash["id"] = json!("1234");
        let mut ambiguous = entry.clone();
        ambiguous["tags"] = json!([TAG, owner, runtime::workload_id("other:prod")]);
        let mut malformed_tags = entry.clone();
        malformed_tags["tags"] = json!(TAG);
        for bad in [
            entry.to_string(),
            json!([malformed_tags]).to_string(),
            format!("[{entry}"),
            format!("{single} trailing"),
            json!([entry, entry]).to_string(),
            json!([no_tag]).to_string(),
            json!([wrong_host]).to_string(),
            json!([wrong_hash]).to_string(),
            json!([ambiguous]).to_string(),
        ] {
            fs::write(&path, bad)?;
            let error = read(MAX_BYTES).await.unwrap_err();
            assert_eq!(
                crate::problem::presentation(&error).unwrap().key,
                "server.backup.catalog"
            );
            assert!(!error.to_string().contains("foreign"));
        }
        fs::write(&path, single)?;
        let mut failure = program("/usr/bin/cat");
        failure.arg(&path).arg(tmp.path().join("absent"));
        assert!(list(&mut failure, tmp.path(), "sandbox").await.is_err());
        // A provider can include verbose paths and summaries. They neither
        // count towards the in-memory row metadata nor change the identity.
        use std::io::Write;
        let mut file = std::io::BufWriter::new(fs::File::create(&path)?);
        file.write_all(b"[")?;
        let extra = "x".repeat(4096);
        for i in 0..3072 {
            if i > 0 {
                file.write_all(b",")?;
            }
            let mut row = entry.clone();
            row["id"] = json!(format!("{i:064x}"));
            row["paths"] = json!([extra]);
            serde_json::to_writer(&mut file, &row)?;
        }
        file.write_all(b"]")?;
        file.flush()?;
        assert!(fs::metadata(&path)?.len() > 12 * 1024 * 1024);
        let rows = read(MAX_BYTES).await?;
        assert_eq!(rows.len(), 3072);
        assert_eq!(rows[&format!("{:064x}", 3071)], owner);
        Ok(())
    }
}
