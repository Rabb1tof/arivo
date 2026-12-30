use super::*;
use ed25519_dalek::{Signer, SigningKey};
use std::fs;

fn document(tag: &str, version: &str, line: &str) -> String {
    format!("# History\n\n<!-- arivo-notes-v1 {tag} -->\n\nEnglish\n\n## v{version}\n\n- {line}\n")
}
fn publish(folder: &Path, signer: &SigningKey, lang: &str, body: &str) -> Result<()> {
    let (file, signature) = files(lang);
    fs::write(folder.join(file), body)?;
    fs::write(
        folder.join(signature),
        signer.sign(body.as_bytes()).to_bytes(),
    )?;
    Ok(())
}

#[test]
fn embedded_history_contains_every_version_and_preserves_every_entry() -> Result<()> {
    let rows = history().as_array().unwrap();
    let canonical = include_str!("../../CHANGELOG.md");
    assert_eq!(rows.len(), canonical.matches("\n## v").count());
    assert!(rows.len() > 24);
    assert_eq!(rows.last().unwrap()["version"], "0.1.0");
    assert_eq!(rows[0]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        SOURCES.iter().map(|(tag, _)| *tag).collect::<Vec<_>>(),
        crate::language::available("notes")
    );
    for (tag, bytes) in SOURCES {
        let doc = unpack(tag, bytes)?;
        assert_eq!(rows.len(), doc.len());
        for (row, item) in rows.iter().zip(doc) {
            assert_eq!(row["version"], item.version);
            let translated = if *tag == "en" {
                row
            } else {
                &row["translations"][tag]
            };
            assert_eq!(translated["language"], *tag);
            assert_eq!(translated["version"], row["version"]);
            assert_eq!(translated["changes"], json!(item.changes));
            assert_eq!(item.changes.len(), row["changes"].as_array().unwrap().len());
        }
    }
    assert!(
        rows.last().unwrap()["translations"]["ru"]["changes"][0]
            .as_str()
            .unwrap()
            .contains("Первая версия")
    );
    assert!(!allowed_file("CHANGELOG.en.md"));
    assert!(!allowed_file("CHANGELOG.zz.md"));
    assert!(!allowed_file("../CHANGELOG.md"));
    assert!(unpack("en", b"unreadable").is_err());
    Ok(())
}

#[test]
fn no_silent_truncation_or_mislabeled_fallback() {
    let line = "Ä".repeat(360);
    let valid = document("de", "1.2.3", &line);
    assert_eq!(parse(&valid, "de").unwrap()[0].changes, [line]);
    let too_many = format!("{valid}{}", "- Update\n".repeat(24));
    for wrong in [
        valid.replace("v1.2.3", "v1.bad"),
        valid.replace("de -->", "ru -->"),
        valid.replace("<!-- arivo-notes-v1 de -->", ""),
        format!("{valid}## v1.2.3\n- Duplicate\n"),
        format!("{valid}## v1.2.2\n"),
        format!("{valid}-   \n"),
        format!("{valid}Truncated\n"),
        format!("{valid}<!-- arivo-notes-v1 de -->\n"),
        document("de", "1.2.3", &"ä".repeat(361)),
        too_many,
        "a".repeat(128 * 1024 + 1),
    ] {
        assert!(parse(&wrong, "de").is_err());
    }
}

#[tokio::test]
async fn local_mirror_keeps_verified_english_when_a_translation_is_invalid() -> Result<()> {
    let channel = tempfile::tempdir()?;
    let tmp = tempfile::tempdir()?;
    let signer = SigningKey::from_bytes(&rand::random());
    let reader = Channel {
        base: format!("file://{}", channel.path().display()),
        key: signer.verifying_key(),
    };
    let version = "2.1.4-rc.2";
    let en = document("en", version, "Inspect the update before installation.");
    let de = document("de", version, "Prüfen Sie das Update vor der Installation.");
    let ru = document("ru", version, "Проверьте обновление перед установкой.");
    publish(channel.path(), &signer, "en", &en)?;
    publish(channel.path(), &signer, "de", &de)?;
    publish(channel.path(), &signer, "ru", &ru)?;
    let read = async || reader.release_notes(tmp.path(), version).await;
    let valid = read().await?;
    assert_eq!(valid["language"], "en");
    assert_eq!(valid["version"], version);
    assert_eq!(
        valid["translations"]["de"]["changes"][0],
        "Prüfen Sie das Update vor der Installation."
    );
    assert_eq!(
        valid["translations"]["ru"]["changes"][0],
        "Проверьте обновление перед установкой."
    );
    fs::remove_file(channel.path().join("CHANGELOG.de.sig"))?;
    let fallback = read().await?;
    assert_eq!(fallback["changes"], valid["changes"]);
    assert_eq!(fallback["version"], version);
    assert_eq!(fallback["translations"]["ru"], valid["translations"]["ru"]);
    assert!(fallback["translations"].get("de").is_none());
    for wrong in [
        ru.clone(),
        de.replace(version, "2.1.4-rc.1"),
        format!(
            "{}## v{version}\n- Earlier version\n",
            document("de", "3.0.0", "Another release")
        ),
        format!("{de}- Irrelevant entry\n"),
        document("de", version, &"ü".repeat(361)),
        format!("{de}{}", "a".repeat(128 * 1024)),
    ] {
        publish(channel.path(), &signer, "de", &wrong)?;
        assert_eq!(read().await?, fallback);
    }
    publish(channel.path(), &signer, "de", &de)?;
    fs::write(
        channel.path().join("CHANGELOG.de.md"),
        de.replace("Prüfen", "Testen"),
    )?;
    assert_eq!(read().await?, fallback);
    publish(channel.path(), &signer, "de", &de)?;
    assert_eq!(read().await?, valid);
    publish(channel.path(), &signer, "en", &ru)?;
    assert!(read().await.is_err());
    publish(channel.path(), &signer, "en", &en)?;
    fs::write(channel.path().join("CHANGELOG.sig"), [0u8; 64])?;
    assert!(read().await.is_err());
    assert!(
        reader
            .download("CHANGELOG.unknown.md", &tmp.path().join("bad"), 128 * 1024)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn earlier_signed_russian_channel_remains_distinct_from_english() -> Result<()> {
    let channel = tempfile::tempdir()?;
    let tmp = tempfile::tempdir()?;
    let signer = SigningKey::from_bytes(&rand::random());
    let reader = Channel {
        base: format!("file://{}", channel.path().display()),
        key: signer.verifying_key(),
    };
    let original = "# История версий Arivo\n\n## v0.3.3\n\n- Проверьте копию.\n";
    publish(channel.path(), &signer, "en", original)?;
    let reply = reader.release_notes(tmp.path(), "0.3.3").await?;
    assert_eq!(reply["language"], "ru");
    assert_eq!(reply["changes"], json!(["Проверьте копию."]));
    assert!(reply.get("translations").is_none());
    assert!(reader.release_notes(tmp.path(), "0.3.2").await.is_err());
    Ok(())
}
