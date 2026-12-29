use super::*;
use std::os::unix::fs::symlink;

fn fixture(dir: &Path) -> Result<RecoveryFiles> {
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let owner = dir.join("unit");
    let site = dir.join("routes.json");
    let rules = dir.join("dynamic.yml");
    write_atomic(&owner, "managed gateway", 0o644)?;
    write_atomic(&site, "first routes", 0o600)?;
    write_atomic(&rules, "first rules", 0o444)?;
    let files = RecoveryFiles {
        owners: vec![owner],
        configs: vec![(site, 0o600), (rules, 0o444)],
    };
    files.record(dir)?;
    Ok(files)
}

fn archive(dir: &Path, files: &RecoveryFiles) -> Result<()> {
    let path = dir.join("gateway.tar");
    let mut tar = std::process::Command::new("/usr/bin/tar");
    tar.env_clear()
        .current_dir("/")
        .arg("-cf")
        .arg(&path)
        .arg("--");
    for (name, _) in &files.configs {
        tar.arg(name.strip_prefix("/")?);
    }
    tar.arg(dir.join("private.key").strip_prefix("/")?);
    assert!(tar.output()?.status.success());
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[tokio::test]
async fn backup_only_repairs_missing_configs_and_does_not_replace_newer_keys() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let files = fixture(dir)?;
    let key = dir.join("private.key");
    fs::write(&key, "old key")?;
    archive(dir, &files)?;
    fs::write(&key, "new key")?;
    let routes = &files.configs[0].0;
    let rules = &files.configs[1].0;
    fs::remove_file(routes)?;
    write_atomic(rules, "new rules", 0o444)?;
    files.repair(dir).await?;
    assert_eq!(fs::read_to_string(routes)?, "first routes");
    assert_eq!(fs::metadata(routes)?.permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read_to_string(rules)?, "new rules");
    assert_eq!(fs::read_to_string(&key)?, "new key");
    fs::remove_file(&key)?;
    fs::remove_file(rules)?;
    files.repair(dir).await?;
    assert_eq!(fs::read_to_string(rules)?, "first rules");
    assert_eq!(fs::metadata(rules)?.permissions().mode() & 0o777, 0o444);
    assert!(!key.exists());
    fs::remove_file(dir.join("gateway.tar"))?;
    files.repair(dir).await?;
    Ok(())
}

#[tokio::test]
async fn backup_rejects_replaced_owner_symlinks_and_modified_archive_before_publication()
-> Result<()> {
    for case in [
        "owner",
        "link",
        "stored-link",
        "checksum",
        "index",
        "archive-link",
    ] {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let files = fixture(dir)?;
        let key = dir.join("private.key");
        let routes = &files.configs[0].0;
        let rules = &files.configs[1].0;
        fs::write(&key, "unrelated")?;
        if case == "stored-link" {
            fs::remove_file(rules)?;
            symlink(&key, rules)?;
        } else if case == "checksum" {
            write_atomic(rules, "corrupt rules", 0o444)?;
        }
        archive(dir, &files)?;
        fs::remove_file(routes)?;
        fs::remove_file(rules)?;
        match case {
            "owner" => write_atomic(&files.owners[0], "other service", 0o644)?,
            "link" => symlink(&key, rules)?,
            "index" => fs::remove_file(dir.join("gateway-files.json"))?,
            "archive-link" => {
                let archive = dir.join("gateway.tar");
                fs::remove_file(&archive)?;
                symlink(&key, &archive)?;
            }
            _ => (),
        }
        assert!(files.repair(dir).await.is_err(), "{case}");
        assert!(!routes.exists(), "{case}");
        assert_eq!(rules.is_symlink(), case == "link");
        assert_eq!(fs::read_to_string(&key)?, "unrelated");
    }
    Ok(())
}
