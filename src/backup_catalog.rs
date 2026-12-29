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
const TOO_LARGE: &str = "Слишком большой список restic. Пределы составляют 128 МиБ и 200 000 снимков на хранилище. Очистка отменена";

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
            f.write_str("метки снимка Arivo")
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
                    return Err(A::Error::custom("Неоднозначный владелец снимка"));
                }
            }
            found
                .filter(|_| arivo)
                .ok_or_else(|| A::Error::custom("Нет отметки инстанса в списке снимков"))
        }
    }
    deserializer.deserialize_seq(Tags)
}

struct Records<'a>(&'a str);

impl<'de> Visitor<'de> for Records<'_> {
    type Value = BTreeMap<String, String>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("список снимков restic")
    }

    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut snapshots = BTreeMap::new();
        while let Some(entry) = seq.next_element::<Entry>()? {
            if snapshots.len() >= MAX_ENTRIES {
                return Err(A::Error::custom(TOO_LARGE));
            }
            if !valid_hash(&entry.id) || entry.hostname != self.0 {
                return Err(A::Error::custom(
                    "Не подтверждены номер или хранилище снимка",
                ));
            }
            if snapshots.insert(entry.id, entry.owner).is_some() {
                return Err(A::Error::custom("Повтор номера снимка"));
            }
        }
        Ok(snapshots)
    }
}

fn decode(mut file: fs::File, namespace: &str) -> Result<BTreeMap<String, String>> {
    file.rewind()?;
    let mut json = serde_json::Deserializer::from_reader(BufReader::new(file));
    let rows = serde::Deserializer::deserialize_seq(&mut json, Records(namespace))
        .and_then(|rows| json.end().map(|()| rows));
    rows.map_err(|error| {
        // Never echo provider-controlled paths or strings into a public reply.
        if error.to_string().starts_with(TOO_LARGE) {
            anyhow::anyhow!(TOO_LARGE)
        } else {
            anyhow::anyhow!(
                "Проверьте полноту списка restic, номера и принадлежность снимков. Очистка отменена"
            )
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
        .context("Не удалось запустить restic")?;
    let stdout = child.stdout.take().context("Нет ответа restic")?;
    let namespace = namespace.to_owned();
    tokio::time::timeout(Duration::from_secs(120), async {
        let bytes = tokio::io::copy(&mut stdout.take(limit + 1), &mut out).await?;
        ensure!(bytes <= limit, TOO_LARGE);
        ensure!(
            child.wait().await?.success(),
            "Не удалось открыть хранилище. Проверьте адрес, права и пароль"
        );
        out.flush().await?;
        let file = out.into_std().await;
        tokio::task::spawn_blocking(move || decode(file, &namespace)).await?
    })
    .await
    .context("Не удалось получить полный список restic за 120 секунд. Очистка отменена")?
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
        assert!(
            read(single.len() as u64 - 1)
                .await
                .unwrap_err()
                .to_string()
                .contains("Слишком большой")
        );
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
            assert!(read(MAX_BYTES).await.is_err());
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
