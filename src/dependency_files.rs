//! Edit only exact scalar tokens. Preserve formatting, comments, key order,
//! line endings, and unrelated (possibly private) fields byte for byte.
use super::{Change, LOCK, MANIFEST, PYTHON, Patch, git::Repository};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::de::{Deserializer as _, MapAccess, Visitor};
use serde_json::{Value, json, value::RawValue};
use std::{collections::BTreeMap, fmt, time::Duration};

fn version(source: &str, s: &str) -> Option<Vec<u32>> {
    if s.len() > 48 {
        return None;
    }
    let parts = s
        .split('.')
        .map(|p| {
            if p.is_empty()
                || (p.len() > 1 && p.starts_with('0'))
                || !p.bytes().all(|c| c.is_ascii_digit())
            {
                return None;
            }
            p.parse::<u32>().ok()
        })
        .collect::<Option<Vec<_>>>()?;
    let ok = if source == LOCK {
        parts.len() == 3
    } else {
        (2..=4).contains(&parts.len())
    };
    ok.then_some(parts)
}

pub(crate) fn supported(source: &str, name: &str, current: &str) -> bool {
    matches!(source, LOCK | PYTHON)
        && version(source, current).is_some()
        && name.len() <= 200
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        && !name.contains("..")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        && (source != LOCK || name == name.to_ascii_lowercase())
}

pub(super) fn validate(c: &Change) -> Result<()> {
    ensure!(
        supported(&c.source, &c.name, &c.version),
        "Поддерживаются точные версии в requirements.txt и прямые npm-пакеты без области @scope"
    );
    let mut before = version(&c.source, &c.version).unwrap();
    let mut after = version(&c.source, &c.target)
        .context("Укажите числовую версию без диапазона, например 1.2.3")?;
    before.resize(4, 0);
    after.resize(4, 0);
    ensure!(
        after > before,
        "Новая версия должна быть выше установленной"
    );
    Ok(())
}

struct Edits<'a> {
    raw: &'a str,
    replacements: Vec<(usize, usize, String)>,
    diff: Vec<Value>,
}
impl<'a> Edits<'a> {
    fn new(raw: &'a str) -> Self {
        Self {
            raw,
            replacements: Vec::new(),
            diff: Vec::new(),
        }
    }
    fn replace(
        &mut self,
        c: &Change,
        field: &str,
        token: &'a str,
        before: &str,
        after: &str,
    ) -> Result<()> {
        let replacement = if c.source == LOCK {
            ensure!(
                serde_json::from_str::<String>(token).ok().as_deref() == Some(before),
                "В package.json и package-lock.json нужны одинаковые точные версии без диапазонов"
            );
            serde_json::to_string(after)?
        } else {
            ensure!(token == before, "Версия в requirements.txt изменилась");
            after.to_owned()
        };
        // RawValue::get and the Python parser only supply slices of self.raw.
        let start = (token.as_ptr() as usize)
            .checked_sub(self.raw.as_ptr() as usize)
            .context("Не удалось определить положение изменения")?;
        let end = start + token.len();
        ensure!(
            self.raw.get(start..end) == Some(token),
            "Не удалось проверить положение изменения"
        );
        self.replacements.push((start, end, replacement));
        self.diff
            .push(json!({"name":c.name,"field":field,"before":before,"after":after}));
        Ok(())
    }
    fn finish(mut self, path: String) -> Result<Patch> {
        self.replacements.sort_by_key(|r| r.0);
        let mut content = String::new();
        let mut cursor = 0;
        for (start, end, value) in self.replacements {
            ensure!(cursor <= start, "В файле есть неоднозначные изменения");
            content.push_str(&self.raw[cursor..start]);
            content.push_str(&value);
            cursor = end;
        }
        content.push_str(&self.raw[cursor..]);
        ensure!(
            !self.diff.is_empty() && content.len() <= super::MAX_FILE,
            "Проверьте размер и содержимое обновлённого файла"
        );
        Ok(Patch {
            path,
            content,
            diff: self.diff,
        })
    }
}

fn python(path: String, raw: &str, changes: &[Change]) -> Result<Patch> {
    let mut edits = Edits::new(raw);
    let canonical = |name: &str| {
        name.split(['.', '-', '_'])
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("-")
            .to_ascii_lowercase()
    };
    for change in changes.iter().filter(|c| c.source == PYTHON) {
        let key = canonical(&change.name);
        let mut seen = false;
        for line in raw.lines() {
            let code = line.split_once('#').map(|s| s.0).unwrap_or(line).trim();
            if code.is_empty() {
                continue;
            }
            ensure!(
                !code.ends_with('\\')
                    && !code.contains("--hash")
                    && !code.starts_with("--require-hashes")
                    && !["-r", "-c", "--constraint", "--requirement"]
                        .iter()
                        .any(|flag| code.starts_with(flag)),
                "Для requirements.txt с хешами, переносами строк или вложенными файлами подготовьте обновление вручную"
            );
            let name = code
                .split(|c: char| !(c.is_ascii_alphanumeric() || ".-_".contains(c)))
                .next()
                .unwrap_or("");
            if canonical(name) != key {
                continue;
            }
            ensure!(
                !seen && name == change.name,
                "В requirements.txt несколько требований для одного пакета"
            );
            let pinned = code[name.len()..]
                .trim_start()
                .strip_prefix("==")
                .map(str::trim)
                .filter(|s| *s == change.version)
                .context("Выберите отдельную строку вида пакет==1.2.3 без условий и хешей")?;
            edits.replace(change, "==", pinned, &change.version, &change.target)?;
            seen = true;
        }
        ensure!(seen, "Выбранная строка не найдена в requirements.txt");
    }
    edits.finish(path)
}

type Object<'a> = BTreeMap<String, &'a RawValue>;

// Deserializing straight into a map would silently discard duplicate fields.
// Reject them on every object used to select a replacement.
fn object(raw: &str) -> Result<Object<'_>> {
    struct Unique;
    impl<'de> Visitor<'de> for Unique {
        type Value = Object<'de>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("JSON object")
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut fields = Object::new();
            while let Some((name, value)) = map.next_entry()? {
                if fields.insert(name, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate field"));
                }
            }
            Ok(fields)
        }
    }
    let mut de = serde_json::Deserializer::from_str(raw);
    let result = de
        .deserialize_map(Unique)
        .map_err(|_| anyhow::anyhow!("Нужен корректный npm-файл без повторяющихся ключей"))?;
    de.end().context("После объекта npm есть лишние данные")?;
    Ok(result)
}
fn get<'a>(fields: &Object<'a>, name: &str) -> Result<&'a str> {
    fields.get(name).map(|value|value.get())
        .context("Нужны согласованные package.json и package-lock.json с прямой зависимостью и контрольной суммой")
}

pub(crate) fn archive(name: &str, version: &str) -> String {
    format!("https://registry.npmjs.org/{name}/-/{name}-{version}.tgz")
}

fn integrity(value: &Value) -> Result<&str> {
    value["integrity"]
        .as_str()
        .filter(|s| {
            s.len() == 95
                && s.strip_prefix("sha512-")
                    .is_some_and(|encoded| STANDARD.decode(encoded).is_ok_and(|v| v.len() == 64))
        })
        .context("Нет проверяемой контрольной суммы SHA-512 в данных npm")
}

async fn metadata(c: &Change) -> Result<Value> {
    #[cfg(not(test))]
    let base = "https://registry.npmjs.org";
    #[cfg(test)]
    let base = format!("http://127.0.0.1:{}", TEST_REGISTRY.get());
    let client = reqwest::Client::builder()
        .https_only(!cfg!(test))
        .no_proxy()
        .user_agent("Arivo")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()?;
    // Only the validated public name + target version leave this node.
    // Never use project .npmrc, download a tarball, run npm, or forward Git credentials.
    let mut result = client
        .get(format!("{base}/{}/{}", c.name, c.target))
        .send()
        .await
        .context("Не удалось связаться с registry.npmjs.org")?;
    ensure!(
        result.status().is_success(),
        "Проверьте версию. Реестр npm не вернул данные пакета"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = result
        .chunk()
        .await
        .context("Не удалось получить данные npm")?
    {
        ensure!(
            bytes.len() + chunk.len() <= 512 * 1024,
            "Слишком большой ответ npm"
        );
        bytes.extend_from_slice(&chunk);
    }
    let meta: Value = serde_json::from_slice(&bytes).context("Не удалось прочитать ответ npm")?;
    ensure!(
        meta["name"] == c.name
            && meta["version"] == c.target
            && meta["dist"]["tarball"] == archive(&c.name, &c.target),
        "Реестр npm не подтвердил точную версию и публичный архив"
    );
    Ok(meta)
}

fn compatible(old: &Value, meta: &Value) -> Result<()> {
    for k in [
        "dependencies",
        "optionalDependencies",
        "peerDependencies",
        "peerDependenciesMeta",
        "engines",
        "bin",
        "os",
        "cpu",
        "libc",
    ] {
        let empty = |v: &Value| v.is_null() || v.as_object().is_some_and(|o| o.is_empty());
        ensure!(
            old[k] == meta[k] || (empty(&old[k]) && empty(&meta[k])),
            "У новой версии меняются зависимости или требования к окружению. Обновите lock-файл вручную"
        );
    }
    for k in ["funding", "license"] {
        ensure!(
            old[k].is_null() || old[k] == meta[k],
            "Поменялись дополнительные сведения npm. Обновите lock-файл вручную"
        );
    }
    ensure!(
        ![
            "link",
            "inBundle",
            "hasInstallScript",
            "hasShrinkwrap",
            "optional",
            "peer"
        ]
        .iter()
        .any(|k| old[*k] == true)
            && !["preinstall", "install", "postinstall"]
                .iter()
                .any(|k| meta["scripts"].get(k).is_some())
            && ![
                "bundledDependencies",
                "bundleDependencies",
                "_hasShrinkwrap",
                "gypfile"
            ]
            .iter()
            .any(|k| meta[*k] == true || meta[*k].as_array().is_some_and(|a| !a.is_empty())),
        "Пакет с установочными скриптами, вложенным архивом или особым способом установки обновите вручную"
    );
    Ok(())
}

async fn npm(manifest: &str, lock: &str, changes: &[Change], prefix: &str) -> Result<Vec<Patch>> {
    let package = object(manifest)?;
    let fields = object(lock)?;
    let packages = object(get(&fields, "packages")?)?;
    let root = object(get(&packages, "")?)?;
    let model: Value = serde_json::from_str(lock).context("Проверьте package-lock.json")?;
    let entries = model["packages"]
        .as_object()
        .context("Нет списка пакетов в lock-файле")?;
    let v2 = model["lockfileVersion"] == 2;
    ensure!(
        v2 || (model["lockfileVersion"] == 3 && !fields.contains_key("dependencies")),
        "Подходит package-lock.json версии 2 или 3"
    );
    ensure!(
        !["overrides", "resolutions", "workspaces"]
            .iter()
            .any(|k| package.contains_key(*k) || root.contains_key(*k))
            && entries.iter().all(|(key, value)| (key.is_empty()
                || key.starts_with("node_modules/"))
                && value["link"] != true),
        "Для workspace, локальных ссылок и overrides подготовьте изменения вручную"
    );
    let mut pkg = Edits::new(manifest);
    let mut pinned = Edits::new(lock);
    for c in changes.iter().filter(|c| c.source == LOCK) {
        let name = c.name.as_str();
        let mut section = None;
        for group in [
            "dependencies",
            "devDependencies",
            "optionalDependencies",
            "peerDependencies",
        ] {
            let scalar = |fields: &Object<'_>| -> Result<bool> {
                Ok(if fields.contains_key(group) {
                    object(get(fields, group)?)?.contains_key(name)
                } else {
                    false
                })
            };
            let direct = scalar(&package)?;
            ensure!(
                direct == scalar(&root)?,
                "В package-lock.json не совпадает список зависимостей проекта"
            );
            if direct {
                ensure!(
                    section.is_none() && matches!(group, "dependencies" | "devDependencies"),
                    "Подойдут только обычные прямые зависимости или devDependencies"
                );
                section = Some(group);
            }
        }
        let group = section.context("Пакет не является прямой зависимостью в package.json")?;
        let key = format!("node_modules/{name}");
        let old = &model["packages"][&key];
        let row = object(get(&packages, &key)?)?;
        ensure!(
            old["version"] == c.version
                && old["resolved"] == archive(name, &c.version)
                && (old["name"].is_null() || old["name"] == name),
            "Нужна точная версия прямого npm-пакета из registry.npmjs.org"
        );
        let before = integrity(old)?;
        ensure!(
            !entries.iter().any(|(path, item)| !path.is_empty()
                && (path.ends_with(&format!("/{key}"))
                    || [
                        "dependencies",
                        "devDependencies",
                        "optionalDependencies",
                        "peerDependencies"
                    ]
                    .iter()
                    .any(|group| item[*group].get(name).is_some()))),
            "От этого пакета зависят другие библиотеки. Пересоберите граф зависимостей вручную"
        );
        pkg.replace(
            c,
            group,
            get(&object(get(&package, group)?)?, name)?,
            &c.version,
            &c.target,
        )?;
        pinned.replace(
            c,
            &format!("packages[\"\"] · {group}"),
            get(&object(get(&root, group)?)?, name)?,
            &c.version,
            &c.target,
        )?;
        let mut rows = vec![(row, "packages".to_owned())];
        if v2 {
            let legacy = object(get(&fields, "dependencies")?)?;
            rows.push((object(get(&legacy, name)?)?, "dependencies".into()));
        }
        let meta = metadata(c).await?;
        compatible(old, &meta)?;
        let after = integrity(&meta["dist"])?;
        for (fields, group) in rows {
            for (field, old, new) in [
                ("version", c.version.clone(), c.target.clone()),
                (
                    "resolved",
                    archive(name, &c.version),
                    archive(name, &c.target),
                ),
                ("integrity", before.into(), after.into()),
            ] {
                pinned.replace(
                    c,
                    &format!("{group} · {field}"),
                    get(&fields, field)?,
                    &old,
                    &new,
                )?;
            }
        }
    }
    Ok(vec![
        pkg.finish(format!("{prefix}{MANIFEST}"))?,
        pinned.finish(format!("{prefix}{LOCK}"))?,
    ])
}

pub(super) async fn prepare(
    source: &Repository<'_>,
    directory: &str,
    changes: &[Change],
) -> Result<Vec<Patch>> {
    let prefix = if directory.is_empty() {
        String::new()
    } else {
        format!("{directory}/")
    };
    let mut result = Vec::new();
    if changes.iter().any(|c| c.source == PYTHON) {
        let path = format!("{prefix}{PYTHON}");
        let body = source
            .file(&path)
            .await?
            .context("Нет requirements.txt в каталоге проекта")?;
        result.push(python(path, &body, changes)?);
    }
    if changes.iter().any(|c| c.source == LOCK) {
        let paths = [
            "npm-shrinkwrap.json",
            "yarn.lock",
            "pnpm-lock.yaml",
            "bun.lock",
            "bun.lockb",
        ]
        .iter()
        .map(|name| format!("{prefix}{name}"))
        .collect::<Vec<_>>();
        ensure!(
            !source.conflicts(&paths).await?,
            "В каталоге есть другие lock-файлы JavaScript. Сверьте изменения вручную"
        );
        let manifest = source
            .file(&format!("{prefix}{MANIFEST}"))
            .await?
            .context("Нет package.json рядом с lock-файлом")?;
        let lock = source
            .file(&format!("{prefix}{LOCK}"))
            .await?
            .context("Нет package-lock.json")?;
        result.extend(npm(&manifest, &lock, changes, &prefix).await?);
    }
    Ok(result)
}

#[cfg(test)]
thread_local! {pub(super) static TEST_REGISTRY:std::cell::Cell<u16>=const {std::cell::Cell::new(0)};}
