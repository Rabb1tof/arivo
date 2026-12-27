//! Root-only restic repository. The web process never reads the persisted
//! password or provider credentials. All commands are built from typed fields.
use super::*;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use tokio::process::Command;

const TAG: &str = "arivo-backup-v1";
const INDEX: &str = "snapshots.json";
const SETTINGS: &str = "destination.json";
pub(super) fn restic() -> PathBuf {
    #[cfg(test)]
    if let Some(bin) = std::env::var_os("ARIVO_TEST_RESTIC") {
        return bin.into();
    }
    "/usr/bin/restic".into()
}

fn directory(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        fs::DirBuilder::new().mode(0o700).create(path)?;
    }
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir()
            && m.uid() == fs::metadata(path.parent().context("Нет родительской папки")?)?.uid()
            && m.mode() & 0o077 == 0
            && path.canonicalize()? == path,
        "Папка копий должна принадлежать владельцу и иметь права 0700"
    );
    Ok(())
}

pub(super) fn work(root: &Path) -> Result<PathBuf> {
    let d = root.join("recovery");
    directory(&d)?;
    Ok(d)
}

fn local(root: &Path) -> PathBuf {
    if cfg!(test) {
        root.join("archive")
    } else {
        PathBuf::from("/var/backups/arivo")
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Settings {
    pub kind: String,
    pub namespace: String,
    endpoint: String,
    bucket: String,
    region: String,
    access_key: String,
    secret_key: String,
    login: String,
    password: String,
    pub keep: u16,
}
impl Settings {
    fn validate(&self) -> Result<()> {
        ensure!(
            crate::deploy::slug(&self.namespace) && (1..=90).contains(&self.keep),
            "Укажите имя хранилища и число копий от 1 до 90"
        );
        ensure!(
            self.password.chars().count() >= 16
                && self.password.len() <= 256
                && self.password.trim() == self.password
                && !self.password.chars().any(|c| c.is_control()),
            "Придумайте пароль от 16 символов без пробелов по краям"
        );
        ensure!(
            matches!(self.kind.as_str(), "local" | "s3" | "sftp"),
            "Выберите место хранения"
        );
        if self.kind == "s3" {
            let url = url::Url::parse(&self.endpoint).context("Укажите HTTPS-адрес S3")?;
            ensure!(
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && self.endpoint.trim_end_matches('/') == url.origin().ascii_serialization(),
                "Укажите только HTTPS-адрес S3 без имени пользователя, пароля и пути"
            );
            ensure!(
                (3..=63).contains(&self.bucket.len())
                    && !self.bucket.contains("..")
                    && self.bucket.bytes().all(|b| b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || b".-".contains(&b))
                    && self.bucket.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && self.bucket.ends_with(|c: char| c.is_ascii_alphanumeric()),
                "Проверьте имя бакета"
            );
            ensure!(
                self.region.len() <= 64
                    && self
                        .region
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                "Проверьте регион S3"
            );
            ensure!(
                [&self.access_key, &self.secret_key]
                    .iter()
                    .all(|s| !s.is_empty()
                        && s.len() <= 256
                        && s.bytes().all(|b| b.is_ascii_graphic())),
                "Укажите ключи доступа к S3"
            );
        } else {
            ensure!(
                self.access_key.is_empty() && self.secret_key.is_empty(),
                "Ключи S3 нужны только для S3"
            );
        }
        if self.kind == "sftp" {
            crate::util::hostname(&self.endpoint)?;
            ensure!(
                crate::deploy::slug(&self.login),
                "Укажите пользователя SFTP"
            );
        }
        Ok(())
    }
    fn location(&self, root: &Path) -> String {
        match self.kind.as_str() {
            "s3" => format!(
                "s3:{}/{}/arivo/{}",
                self.endpoint.trim_end_matches('/'),
                self.bucket,
                self.namespace
            ),
            "sftp" => format!(
                "sftp:{}@{}:arivo/{}",
                self.login, self.endpoint, self.namespace
            ),
            _ => local(root).join(&self.namespace).display().to_string(),
        }
    }
    fn public(&self, root: &Path) -> Value {
        json!({"kind":self.kind,"namespace":self.namespace,"location":self.location(root),"keep":self.keep,"region":self.region,"bucket":self.bucket,"endpoint":self.endpoint,"login":self.login})
    }
    fn load(root: &Path) -> Result<Self> {
        let file = work(root)?.join(SETTINGS);
        let s: Self = serde_json::from_slice(
            &crate::runtime::read_limited(&file, 16384)
                .context("Сначала подключите хранилище в «Резервных копиях»")?,
        )?;
        s.validate()?;
        Ok(s)
    }
}

pub(super) struct Repository {
    pub settings: Settings,
    dir: PathBuf,
    location: String,
    pass: tempfile::NamedTempFile,
}
// The index is newest first. Protect the newest restorable snapshot even
// when it falls outside the configured limit. Never prune by tag alone.
fn expired<'a>(rows: &'a [Snapshot], id: &str, keep: usize) -> BTreeSet<&'a str> {
    let own = rows.iter().filter(|r| r.id == id);
    let protected = own.clone().find(|r| r.verified()).map(|r| &r.snapshot);
    own.skip(keep)
        .filter(|r| Some(&r.snapshot) != protected)
        .map(|r| r.snapshot.as_str())
        .collect()
}

impl Repository {
    /// A single-use repository for a placement. Never use the node's configured
    /// bucket, password, retention policy or snapshot index for this operation.
    pub(super) async fn temporary(dir: &Path, password: &str, create: bool) -> Result<Self> {
        use std::io::Write;
        directory(dir)?;
        ensure!(
            restic().is_file(),
            "Для переноса нужен restic на обоих серверах"
        );
        let settings = Settings {
            kind: "temporary".into(),
            namespace: "transfer".into(),
            keep: 1,
            ..Default::default()
        };
        let mut pass = tempfile::NamedTempFile::new_in(dir)?;
        pass.write_all(password.as_bytes())?;
        let location = dir.join("repo").display().to_string();
        let repo = Self {
            settings,
            dir: dir.to_owned(),
            location,
            pass,
        };
        if create {
            output(
                repo.command().args(["init", "--repository-version", "2"]),
                180,
                16384,
            )
            .await
            .context("Не удалось подготовить зашифрованную копию для переноса")?;
        }
        Ok(repo)
    }
    pub fn open(root: &Path) -> Result<Self> {
        Self::new(root, Settings::load(root)?)
    }
    fn new(root: &Path, settings: Settings) -> Result<Self> {
        use std::io::Write;
        settings.validate()?;
        ensure!(
            restic().is_file(),
            "На сервере нужен restic. Установите его через менеджер пакетов"
        );
        let dir = work(root)?;
        if settings.kind == "local" {
            let path = local(root);
            if !path.parent().is_some_and(Path::is_dir) {
                fs::create_dir(path.parent().context("Проверьте папку резервных копий")?)?;
            }
            directory(&path)?;
        }
        let location = settings.location(root);
        let mut pass = tempfile::NamedTempFile::new_in(&dir)?;
        pass.write_all(settings.password.as_bytes())?;
        Ok(Self {
            dir,
            settings,
            location,
            pass,
        })
    }
    fn command(&self) -> Command {
        let mut cmd = program(restic().to_str().unwrap_or("/usr/bin/restic"));
        cmd.current_dir(&self.dir)
            .arg("--no-cache")
            .env("RESTIC_REPOSITORY", &self.location)
            .env("RESTIC_PASSWORD_FILE", self.pass.path());
        let s = &self.settings;
        if s.kind == "s3" {
            cmd.env("AWS_ACCESS_KEY_ID", &s.access_key)
                .env("AWS_SECRET_ACCESS_KEY", &s.secret_key)
                .env("AWS_EC2_METADATA_DISABLED", "true");
            if !s.region.is_empty() {
                cmd.env("AWS_DEFAULT_REGION", &s.region);
            }
        }
        if s.kind == "sftp" {
            cmd.args(["-o","sftp.args=-F /dev/null -i /etc/arivo/backup_ed25519 -o IdentitiesOnly=yes -o BatchMode=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=/etc/arivo/backup_known_hosts -o ConnectTimeout=15 -o ClearAllForwardings=yes"]);
        }
        cmd
    }
    fn cache(&self) -> PathBuf {
        self.dir.join(format!("{}-{INDEX}", digest(&self.location)))
    }
    pub fn entries(&self) -> Result<Vec<Snapshot>> {
        let file = self.cache();
        if !file.try_exists()? {
            return Ok(Vec::new());
        }
        Ok(serde_json::from_slice(&crate::runtime::read_limited(
            &file,
            16 * 1024 * 1024,
        )?)?)
    }
    fn save(&self, entries: &[Snapshot]) -> Result<()> {
        write_atomic(&self.cache(), serde_json::to_vec(entries)?, 0o600)
    }
    pub fn select(&self, id: &str, hash: &str) -> Result<Snapshot> {
        valid_id(id)?;
        ensure!(valid_hash(hash), "Выберите копию из списка");
        self.entries()?
            .into_iter()
            .find(|row| row.id == id && row.snapshot == hash)
            .context("Нет такой копии в текущем хранилище. Обновите список")
    }
    pub async fn sync(&self) -> Result<Vec<Snapshot>> {
        let raw = output(
            self.command().args([
                "snapshots",
                "--json",
                "--host",
                &self.settings.namespace,
                "--tag",
                TAG,
            ]),
            120,
            12 * 1024 * 1024,
        )
        .await
        .context("Не удалось открыть хранилище. Проверьте адрес, права и пароль")?;
        let mut current = self
            .entries()?
            .into_iter()
            .enumerate()
            .map(|(index, r)| (r.snapshot.clone(), (index, r)))
            .collect::<BTreeMap<_, _>>();
        let mut rows = Vec::new();
        for entry in serde_json::from_slice::<Vec<Value>>(&raw)? {
            let hash = text(&entry, "id")?;
            ensure!(valid_hash(hash), "Некорректный номер копии");
            let (order, row) = if let Some(known) = current.remove(hash) {
                known
            } else {
                let raw = output(
                    self.command().args(["dump", hash, "/arivo-info.json"]),
                    90,
                    64 * 1024,
                )
                .await
                .context("Не удалось прочитать состав копии")?;
                let mut row: Snapshot = serde_json::from_slice(&raw)?;
                row.validate()?;
                row.snapshot = hash.to_owned();
                row.checked = 0;
                (usize::MAX, row)
            };
            ensure!(
                entry["hostname"] == self.settings.namespace
                    && entry["tags"]
                        .as_array()
                        .is_some_and(|tags| tags.contains(&json!(TAG))
                            && tags.contains(&json!(crate::runtime::workload_id(&row.id)))),
                "Копия другого инстанса"
            );
            rows.push((order, row));
        }
        // Snapshot timestamps have only second precision. Retain the local
        // order for ties instead of relying on the provider's listing order.
        rows.sort_by_key(|(index, r)| (std::cmp::Reverse(r.created), *index));
        let rows: Vec<_> = rows.into_iter().map(|(_, r)| r).collect();
        self.save(&rows)?;
        Ok(rows)
    }
    pub async fn archive(&self, stage: &Path, mut row: Snapshot) -> Result<Snapshot> {
        row.validate()?;
        let tag = crate::runtime::workload_id(&row.id);
        write_atomic(
            &stage.join("arivo-info.json"),
            serde_json::to_vec(&row)?,
            0o600,
        )?;
        let raw = output(
            self.command().current_dir(stage).args([
                "backup",
                "--json",
                "--host",
                &self.settings.namespace,
                "--tag",
                TAG,
                "--tag",
                &tag,
                ".",
            ]),
            7200,
            16 * 1024 * 1024,
        )
        .await
        .context("Копия не завершена. Проверьте место, пароль и доступ к хранилищу")?;
        let result = String::from_utf8_lossy(&raw)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|r| r["message_type"] == "summary")
            .context("Нет подтверждения записи копии")?;
        row.snapshot = text(&result, "snapshot_id")?.into();
        ensure!(valid_hash(&row.snapshot), "Неверный номер созданной копии");
        let mut entries = self.entries()?;
        entries.insert(0, row.clone());
        self.save(&entries)?;
        self.trim(&entries, &row).await?;
        Ok(row)
    }

    async fn trim(&self, entries: &[Snapshot], saved: &Snapshot) -> Result<()> {
        let keep = self.settings.keep as usize;
        let old = expired(entries, &saved.id, keep);
        if old.is_empty() {
            return Ok(());
        }
        let current = self.sync().await?;
        ensure!(
            current
                .iter()
                .any(|r| r.id == saved.id && r.snapshot == saved.snapshot),
            "Новая копия недоступна, очистка отменена"
        );
        let eligible = expired(&current, &saved.id, keep);
        let ids: Vec<_> = eligible
            .intersection(&old)
            .copied()
            .filter(|hash| *hash != saved.snapshot)
            .collect();
        for batch in ids.chunks(128) {
            output(
                self.command()
                    .args(["forget", "--prune", "--quiet"])
                    .args(batch),
                7200,
                2 * 1024 * 1024,
            )
            .await
            .context("Копия сохранена. Ошибка очистки старых копий, проверьте хранилище")?;
        }
        if !ids.is_empty() {
            self.sync().await?;
        }
        Ok(())
    }
    // Do not trust the encrypted size or the remote estimate. Ask restic
    // about the actual snapshot before creating any restored files.
    pub(super) async fn transfer_capacity(&self, row: &Snapshot, limit: u64) -> Result<()> {
        ensure!(valid_hash(&row.snapshot), "Проверьте идентификатор копии");
        let raw = output(
            self.command()
                .args(["stats", "--mode", "restore-size", "--json", &row.snapshot]),
            900,
            16384,
        )
        .await
        .context("Не удалось проверить состав снимка")?;
        let stats: Value = serde_json::from_slice(&raw)?;
        let bytes = stats["total_size"].as_u64().context("Нет размера снимка")?;
        ensure!(
            bytes <= limit
                && stats["total_file_count"]
                    .as_u64()
                    .is_some_and(|n| n <= 1_000_000),
            "Размер копии или число файлов превышают подтверждённый предел"
        );
        ensure!(
            crate::metrics::space(&self.dir)?.2 > bytes.saturating_add(100 * 1024 * 1024),
            "Недостаточно места для распаковки снимка"
        );
        Ok(())
    }

    pub async fn unpack(&self, row: &Snapshot, dir: &Path) -> Result<()> {
        ensure!(valid_hash(&row.snapshot), "Нет номера копии");
        row.validate()?;
        output(
            self.command()
                .args(["restore", &row.snapshot, "--verify", "--quiet", "--target"])
                .arg(dir),
            7200,
            1024 * 1024,
        )
        .await
        .context("Не удалось восстановить и проверить содержимое копии")?;
        let saved: Snapshot = serde_json::from_slice(&regular(dir, "arivo-info.json", 64 * 1024)?)?;
        ensure!(
            saved.id == row.id
                && saved.fingerprint == row.fingerprint
                && saved.created == row.created
                && saved.volumes == row.volumes
                && saved.exports == row.exports,
            "Набор данных изменился"
        );
        Ok(())
    }
    pub async fn verified(&self, row: &mut Snapshot) -> Result<()> {
        let mut all = self.entries()?;
        row.checked = now();
        *all.iter_mut()
            .find(|i| i.snapshot == row.snapshot)
            .context("Копия больше недоступна")? = row.clone();
        self.save(&all)?;
        self.trim(&all, row).await
    }
}
pub(super) fn status(root: &Path, data: &Value) -> Result<Value> {
    let query = listing::Query::parse(data)?;
    let mut rows = Vec::new();
    let mut keep = 0;
    let s = work(root)?.join(SETTINGS);
    let mut result = json!({"executor":true,"backup_window":true,"installed":restic().is_file(),"local":local(root),"settings":null,"items":[]});
    result["trials"] = json!(recovery::trials(&work(root)?)?);
    if s.try_exists()? {
        let settings = Settings::load(root)?;
        result["settings"] = settings.public(root);
        keep = settings.keep as usize;
        if restic().is_file() {
            rows = Repository::new(root, settings)?.entries()?;
        }
    }
    query.page(&mut result, &rows, keep)?;
    Ok(result)
}
pub(super) async fn configure(root: &Path, data: &Value) -> Result<Value> {
    ensure!(
        data["stored"] == true,
        "Сохраните пароль в менеджере паролей вне этого сервера"
    );
    let settings: Settings = serde_json::from_value(data["settings"].clone())
        .context("Проверьте параметры хранилища")?;
    let repo = Repository::new(root, settings)?;
    if data["initialize"] == true {
        output(repo.command().args(["init","--repository-version","2"]),180,16384).await.context("Не удалось создать хранилище. Если копии уже есть, отключите создание и укажите прежний пароль")?;
    }
    repo.sync().await?;
    write_atomic(
        &repo.dir.join(SETTINGS),
        serde_json::to_vec(&repo.settings)?,
        0o600,
    )?;
    status(root, &json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn local_settings() -> Value {
        json!({"settings":{"kind":"local","password":"testing-secret-never-print","namespace":"sandbox","keep":1},"stored":true,"initialize":true})
    }

    #[test]
    fn keep_one_retains_the_last_verified_copy_until_a_new_check_succeeds() {
        let mut rows: Vec<_> = (1..=4)
            .rev()
            .map(|n| Snapshot {
                id: "one:dev".into(),
                snapshot: digest(format!("row-{n}")),
                created: n,
                checked: if n == 1 { 2 } else { 0 },
                ..Default::default()
            })
            .collect();
        rows[1].id = "two:prod".into();
        let old = rows[3].snapshot.clone();
        let failed = rows[2].snapshot.clone();
        assert!(expired(&rows[2..], "one:dev", 1).is_empty());
        assert_eq!(
            expired(&rows, "one:dev", 1),
            BTreeSet::from([failed.as_str()])
        );
        assert!(expired(&rows, "one:dev", 2).is_empty());
        rows[0].checked = 5;
        assert_eq!(
            expired(&rows, "one:dev", 1),
            BTreeSet::from([old.as_str(), failed.as_str()])
        );
    }
    #[test]
    fn destinations_and_secret_boundaries() -> Result<()> {
        let d = tempfile::tempdir()?;
        assert_eq!(status(d.path(), &json!({}))?["backup_window"], true);
        for (kind, options) in [
            (
                "s3",
                json!({"endpoint":"https://storage.example.org:9000","bucket":"arivo-storage","region":"eu","access_key":"AKEY","secret_key":"BSECRET"}),
            ),
            (
                "sftp",
                json!({"endpoint":"backup.example.org","login":"archive"}),
            ),
        ] {
            let mut cfg = local_settings()["settings"].clone();
            cfg["kind"] = json!(kind);
            cfg.as_object_mut()
                .unwrap()
                .extend(options.as_object().unwrap().clone());
            let mut s: Settings = serde_json::from_value(cfg)?;
            s.validate()?;
            let reply = s.public(d.path()).to_string();
            assert!(
                !reply.contains("testing-secret")
                    && !reply.contains("AKEY")
                    && !reply.contains("BSECRET")
            );
            assert!(s.location(d.path()).starts_with(kind));
            for bad in [
                "http://insecure.example.org",
                "example.org;touch",
                "https://person@storage.example.org",
                "https://storage.example.org?cmd=one",
            ] {
                s.endpoint = bad.into();
                assert!(s.validate().is_err());
            }
        }
        let mut bad: Settings = serde_json::from_value(local_settings()["settings"].clone())?;
        bad.namespace = "../escape".into();
        assert!(bad.validate().is_err());
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires disposable TLS S3 and SFTP fixtures from tests/backup_providers.py"]
    async fn loopback_only_providers() -> Result<()> {
        let port = std::env::var("ARIVO_TEST_S3_PORT")?.parse::<u16>()?;
        ensure!(
            std::env::var_os("ARIVO_TEST_RESTIC").is_some(),
            "Use the loopback fixture"
        );
        let s3 = json!({"kind":"s3","endpoint":format!("https://127.0.0.1:{port}"),"bucket":"arivo-fixture","region":"us-east-1","access_key":"testing","secret_key":"testing"});
        let ssh = json!({"kind":"sftp","endpoint":"backup.invalid","login":"archive"});
        for config in [s3, ssh] {
            let d = tempfile::tempdir()?;
            let root = d.path();
            let mut opts = local_settings();
            opts["settings"]
                .as_object_mut()
                .unwrap()
                .extend(config.as_object().unwrap().clone());
            let kind = config["kind"].as_str().unwrap();
            configure(root, &opts)
                .await
                .with_context(|| format!("Opening {kind}"))?;
            let repo = Repository::open(root)?;
            let data = stage(root)?;
            write_atomic(
                &data.path().join("proof"),
                format!("verified-{kind}"),
                0o600,
            )?;
            let row = Snapshot {
                id: "test:prod".into(),
                fingerprint: digest(kind),
                release: "b".repeat(32),
                created: now(),
                ..Default::default()
            };
            let saved = repo.archive(data.path(), row).await?;
            fs::remove_file(repo.cache())?;
            assert_eq!(repo.sync().await?.len(), 1);
            let restored = stage(root)?;
            repo.unpack(&saved, restored.path()).await?;
            assert_eq!(
                regular(restored.path(), "proof", 256)?,
                format!("verified-{kind}").as_bytes()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn encrypted_roundtrip_retention_and_damaged_credentials() -> Result<()> {
        if !restic().is_file() {
            ensure!(
                std::env::var_os("GITHUB_ACTIONS").is_none(),
                "CI needs restic"
            );
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let reply = configure(root, &local_settings()).await?;
        assert!(reply["installed"] == true && !reply.to_string().contains("testing-secret"));
        assert_eq!(
            fs::metadata(work(root)?.join(SETTINGS))?
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let mut bad = local_settings();
        bad["initialize"] = json!(false);
        bad["settings"]["password"] = json!("incorrect-password-for-test");
        assert!(configure(root, &bad).await.is_err());
        let repo = Repository::open(root)?;
        let mut saved = Vec::new();
        for (n, id) in ["one:dev", "two:prod", "one:dev"].iter().enumerate() {
            let stage = stage(root)?;
            write_atomic(&stage.path().join("proof"), format!("data-{n}"), 0o600)?;
            let info = Snapshot {
                id: id.to_string(),
                fingerprint: digest(format!("release-{n}")),
                release: "a".repeat(32),
                created: now(),
                ..Default::default()
            };
            saved.push(repo.archive(stage.path(), info).await?);
        }
        let latest = &saved[2];
        assert!(repo.select("one:dev", &saved[0].snapshot).is_err());
        assert!(repo.select("two:prod", &latest.snapshot).is_err());
        fs::remove_file(repo.cache())?;
        assert_eq!(repo.sync().await?.len(), 2);
        let mut restored = repo.select("one:dev", &latest.snapshot)?;
        let dest = stage(root)?;
        repo.unpack(&restored, dest.path()).await?;
        assert_eq!(regular(dest.path(), "proof", 256)?, b"data-2");
        assert_eq!(restored.checked, 0);
        repo.verified(&mut restored).await?;
        assert!(repo.select("one:dev", &latest.snapshot)?.checked > 0);
        // A failed check never enters verified(). Both the failed snapshot
        // and a later replacement must leave the known-good copy available.
        for n in 3..=4 {
            let stage = stage(root)?;
            write_atomic(&stage.path().join("proof"), format!("data-{n}"), 0o600)?;
            let mut next = repo
                .archive(
                    stage.path(),
                    Snapshot {
                        id: "one:dev".into(),
                        fingerprint: digest(format!("release-{n}")),
                        release: "b".repeat(32),
                        created: now(),
                        ..Default::default()
                    },
                )
                .await?;
            assert_eq!(repo.sync().await?.len(), 3);
            assert!(repo.select("one:dev", &latest.snapshot)?.verified());
            if n == 4 {
                let check = super::super::stage(root)?;
                repo.unpack(&next, check.path()).await?;
                assert_eq!(regular(check.path(), "proof", 256)?, b"data-4");
                repo.verified(&mut next).await?;
                assert!(repo.select("one:dev", &next.snapshot)?.verified());
                assert!(repo.select("one:dev", &latest.snapshot).is_err());
                assert_eq!(repo.sync().await?.len(), 2);
            }
        }
        assert!(repo.select("two:prod", &saved[1].snapshot).is_ok());
        Ok(())
    }
}
