//! Resolve one explicitly authorised project directory. Docker labels supply
//! hints, never authority. Normalisation runs in a private temporary directory
//! over a fixed snapshot and receives no original file paths to open.
use super::*;
use crate::{
    broker::{output, program},
    util::safe_file,
};
use rustix::fs::{Mode, OFlags, openat};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::MetadataExt,
    path::PathBuf,
};

#[path = "compose_git.rs"]
mod git;

const FILE_LIMIT: u64 = 256 * 1024;
const TOTAL: usize = 2 * 1024 * 1024;

#[derive(Default, PartialEq, Eq, Clone, Serialize)]
pub(super) struct Labels {
    pub directory: String,
    pub files: String,
    pub environment: String,
}

// Walk only validated single components. Pin the leaf with O_PATH and
// inspect its type before opening it for a read. No named pipe or device
// is ever opened for data. This works under the installer's systemd filters.
fn opened(dir: &File, name: &str, flags: OFlags) -> std::io::Result<File> {
    use std::os::fd::AsRawFd;
    let mut current = dir.try_clone()?;
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        if matches!(part, "" | "." | "..") {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let mut mode = OFlags::CLOEXEC | OFlags::PATH | OFlags::NOFOLLOW;
        if parts.peek().is_some() || flags.contains(OFlags::DIRECTORY) {
            mode |= OFlags::DIRECTORY;
        }
        current = openat(&current, part, mode, Mode::empty())?.into();
    }
    let kind = current.metadata()?.file_type();
    if kind.is_symlink() || (!kind.is_dir() && !kind.is_file()) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    if flags.contains(OFlags::PATH) || flags.contains(OFlags::DIRECTORY) {
        return Ok(current);
    }
    if !kind.is_file() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    File::open(format!("/proc/self/fd/{}", current.as_raw_fd()))
}

fn metadata(meta: &fs::Metadata) -> Value {
    json!([
        meta.dev(),
        meta.ino(),
        meta.uid(),
        meta.gid(),
        meta.mode(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec()
    ])
}
fn folder(path: &Path) -> Result<File> {
    let relative = path.strip_prefix("/")?.to_str().context("directory")?;
    safe_file(relative)?;
    Ok(opened(
        &File::open("/")?,
        relative,
        OFlags::RDONLY | OFlags::DIRECTORY,
    )?)
}
fn grant(project: &str) -> Result<PathBuf> {
    project_name(project)?;
    let dir = Path::new("/etc/arivo/compose-roots.d");
    match dir.symlink_metadata() {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Path::new(runtime::SOURCES).join(project));
        }
        Err(err) => return Err(err.into()),
        Ok(_) => {
            let handle = folder(dir)?;
            let meta = handle.metadata()?;
            ensure!(meta.uid() == 0 && meta.mode() & 0o022 == 0, "permissions");
            match opened(&handle, project, OFlags::RDONLY) {
                Ok(f) => {
                    let info = f.metadata()?;
                    ensure!(
                        info.is_file()
                            && info.nlink() == 1
                            && info.uid() == 0
                            && info.mode() & 0o022 == 0
                            && info.len() <= 512,
                        "grant"
                    );
                    let mut value = String::new();
                    f.take(513).read_to_string(&mut value)?;
                    let path = Path::new(value.trim());
                    ensure!(path.is_absolute() && path.components().count() >= 3, "root");
                    return Ok(path.to_owned());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(Path::new(runtime::SOURCES).join(project))
}

pub(super) struct Directory {
    pub(super) path: PathBuf,
    handle: File,
    files: BTreeMap<String, String>,
    missing: BTreeSet<String>,
    total: usize,
}

impl Directory {
    #[cfg(test)]
    pub(super) fn fixture(base: &Path) -> Result<Self> {
        Self::new(base, "")
    }

    fn new(base: &Path, chosen: &str) -> Result<Self> {
        ensure!(
            chosen.is_empty() || !chosen.trim_matches('/').is_empty(),
            "outside"
        );
        let chosen = chosen.trim_end_matches('/');
        let path = if chosen.is_empty() || chosen == "." {
            base.to_owned()
        } else {
            base.join(chosen)
        };
        let nested = path.strip_prefix(base).context("outside")?;
        ensure!(
            nested
                .components()
                .all(|v| !v.as_os_str().as_encoded_bytes().starts_with(b".")),
            "hidden"
        );
        let handle = folder(&path)?;
        let m = handle.metadata()?;
        ensure!(
            m.mode() & 0o002 == 0 && m.mode() & 0o555 != 0,
            "unsafe directory"
        );
        Ok(Self {
            path,
            handle,
            files: Default::default(),
            missing: Default::default(),
            total: 0,
        })
    }

    fn relative(&self, raw: &str) -> Result<String> {
        let p = Path::new(raw);
        let name = if p.is_absolute() {
            p.strip_prefix(&self.path)?.to_str().context("name")?
        } else {
            raw.strip_prefix("./").unwrap_or(raw)
        };
        safe_file(name)?;
        ensure!(
            !name
                .split('/')
                .any(|p| p.starts_with('.') && !(p == ".env" || p.starts_with(".env."))),
            "hidden"
        );
        Ok(name.into())
    }

    fn exists(&mut self, name: &str) -> Result<bool> {
        match opened(&self.handle, name, OFlags::PATH) {
            Ok(f) => {
                ensure!(f.metadata()?.is_file(), "type");
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.missing.insert(name.to_owned());
                Ok(false)
            }
            Err(e) => Err(e.into()),
        }
    }

    fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        safe_file(name)?;
        ensure!(self.files.len() < 128, "count");
        let f = opened(&self.handle, name, OFlags::RDONLY)?;
        let info = f.metadata()?;
        ensure!(
            info.is_file()
                && info.mode() & 0o444 != 0
                && info.nlink() == 1
                && info.len() <= FILE_LIMIT,
            "file"
        );
        let mut bytes = Vec::new();
        (&f).take(FILE_LIMIT + 1).read_to_end(&mut bytes)?;
        self.total += bytes.len();
        let identity = metadata(&info);
        ensure!(
            self.total <= TOTAL
                && bytes.len() as u64 == info.len()
                && metadata(&f.metadata()?) == identity,
            "changed"
        );
        let mark = digest(json!([identity, digest(&bytes)]).to_string());
        ensure!(
            self.files
                .insert(name.into(), mark.clone())
                .is_none_or(|old| old == mark),
            "race"
        );
        Ok(bytes)
    }

    pub(super) fn bind(&self, name: &str) -> Result<(String, u64, u64)> {
        let relative = self.relative(name)?;
        // A directory is identified by its mount point. Do not iterate it or
        // hash its mutable contents while the application is running.
        let m = opened(&self.handle, &relative, OFlags::PATH | OFlags::DIRECTORY)?.metadata()?;
        Ok((
            self.path.join(relative).display().to_string(),
            m.dev(),
            m.ino(),
        ))
    }

    pub(super) fn confirm(&mut self, project: &str) -> Result<String> {
        let old = self.handle.metadata()?;
        let current = folder(&self.path)?.metadata()?;
        ensure!(
            self.path.starts_with(grant(project)?)
                && current.dev() == old.dev()
                && current.ino() == old.ino(),
            "root changed"
        );
        for name in std::mem::take(&mut self.missing) {
            ensure!(!self.exists(&name)?, "new input");
        }
        let files = std::mem::take(&mut self.files);
        self.total = 0;
        for (path, mark) in &files {
            self.read(path)?;
            ensure!(self.files.get(path) == Some(mark), "source changed");
        }
        Ok(digest(
            json!([
                self.path,
                current.dev(),
                current.ino(),
                current.uid(),
                current.gid(),
                current.mode(),
                files
            ])
            .to_string(),
        ))
    }

    fn candidates(&mut self, base: bool) -> Result<Vec<String>> {
        let names = if base {
            [
                "compose.yaml",
                "compose.yml",
                "docker-compose.yaml",
                "docker-compose.yml",
            ]
        } else {
            [
                "compose.override.yaml",
                "compose.override.yml",
                "docker-compose.override.yaml",
                "docker-compose.override.yml",
            ]
        };
        let mut found = Vec::new();
        for name in names {
            if self.exists(name)? {
                found.push(name.into());
            }
        }
        Ok(found)
    }

    fn ordered(&self, paths: &[String], labels: &str) -> Result<Vec<String>> {
        let items = if paths.is_empty() && !labels.is_empty() {
            labels.split(',').map(str::to_owned).collect()
        } else {
            paths.to_vec()
        };
        ensure!(items.len() <= 16, "count");
        let result = items
            .iter()
            .map(|name| self.relative(name))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            result.iter().collect::<BTreeSet<_>>().len() == result.len(),
            "duplicates"
        );
        Ok(result)
    }

    fn select(
        &mut self,
        request: &Source,
        labels: &Labels,
        stage: &mut &'static str,
    ) -> Result<Source> {
        let mut source = request.clone();
        let manual = !request.directory.is_empty() || !request.files.is_empty();
        source.directory = self.path.display().to_string();
        if !manual {
            ensure!(
                !labels.directory.is_empty() && !labels.files.is_empty() && labels.files != "-",
                "no context"
            );
        }
        source.files = self.ordered(&request.files, if manual { "" } else { &labels.files })?;
        if source.files.is_empty() {
            *stage = "ambiguous";
            source.files = self.candidates(true)?;
            let overlay = self.candidates(false)?;
            ensure!(source.files.len() == 1 && overlay.len() <= 1, "choose");
            source.files.extend(overlay);
        }
        *stage = "source";
        ensure!(
            source
                .files
                .iter()
                .all(|v| v.ends_with(".yml") || v.ends_with(".yaml") || v.ends_with(".json")),
            "yaml"
        );
        source.environment = self.ordered(
            &request.environment,
            if manual { "" } else { &labels.environment },
        )?;
        if source.environment.is_empty() && self.exists(".env")? {
            source.environment.push(".env".into());
        }
        Ok(source)
    }
}

fn variable(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 128
        && !k.as_bytes()[0].is_ascii_digit()
        && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn references(mut s: &str, known: &BTreeSet<String>) -> Result<()> {
    while let Some((_, tail)) = s.split_once('$') {
        if let Some(after) = tail.strip_prefix('$') {
            s = after;
            continue;
        }
        let braces = tail.starts_with('{');
        let raw = tail.strip_prefix('{').unwrap_or(tail);
        let n = raw
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
            .count();
        let (key, rest) = raw.split_at(n);
        if key.is_empty() && !braces {
            s = tail;
            continue;
        }
        ensure!(variable(key), "variable");
        let fallback = braces && ["-", ":-", "+", ":+"].iter().any(|op| rest.starts_with(op));
        ensure!(known.contains(key) || fallback, "missing");
        s = rest;
    }
    Ok(())
}

fn inspect_values(v: &Value, known: &BTreeSet<String>) -> Result<()> {
    match v {
        Value::String(s) => references(s, known)?,
        Value::Array(a) => {
            for item in a {
                inspect_values(item, known)?;
            }
        }
        Value::Object(o) => {
            for item in o.values() {
                inspect_values(item, known)?;
            }
        }
        _ => (),
    }
    Ok(())
}

/// Only simple dotenv documents can be replayed without consulting a shell.
/// The engine's environment is never used to fill in missing values.
fn dotenv(bytes: &[u8], known: &mut BTreeSet<String>, context: bool) -> Result<Vec<u8>> {
    let mut result = String::new();
    for line in std::str::from_utf8(bytes)?.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let (key, value) = line.split_once('=').context("missing assignment")?;
        let key = key.trim();
        let value = value.trim();
        ensure!(variable(key) && !value.as_bytes().contains(&0), "dotenv");
        if context
            && matches!(
                key,
                "COMPOSE_FILE"
                    | "COMPOSE_ENV_FILES"
                    | "COMPOSE_PROJECT_NAME"
                    | "COMPOSE_PROFILES"
                    | "COMPOSE_PATH_SEPARATOR"
            )
        {
            // Explicit project, file and profile arguments are authoritative.
            continue;
        }
        if context {
            ensure!(
                !key.starts_with("COMPOSE_")
                    && !key.starts_with("DOCKER_")
                    && !matches!(key, "PATH" | "HOME" | "TMPDIR" | "LC_ALL" | "PWD" | "SHELL"),
                "context"
            );
        }
        if value.starts_with(['\'', '"']) {
            ensure!(
                value.len() >= 2
                    && value.as_bytes().first() == value.as_bytes().last()
                    && !value.ends_with("\\\"")
                    && !value.ends_with("\\'"),
                "multiline"
            );
        }
        if !value.starts_with('\'') {
            references(value, known)?;
        }
        known.insert(key.into());
        ensure!(known.len() <= 512, "environment size");
        result.push_str(line);
        result.push('\n');
    }
    Ok(result.into_bytes())
}

pub(super) fn model_input(bytes: &[u8]) -> Result<Value> {
    let v: Value = serde_saphyr::from_slice(bytes).map_err(|_| anyhow::anyhow!("yaml"))?;
    let top = v.as_object().context("project")?;
    ensure!(
        top.keys().all(|k| matches!(
            k.as_str(),
            "services" | "networks" | "volumes" | "version" | "name"
        ) || k.starts_with("x-")),
        "top level"
    );
    if let Some(version) = v.get("version") {
        let raw = version
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| version.to_string());
        ensure!(
            matches!(
                raw.as_str(),
                "2" | "2.0"
                    | "2.1"
                    | "2.2"
                    | "2.3"
                    | "2.4"
                    | "3"
                    | "3.0"
                    | "3.1"
                    | "3.2"
                    | "3.3"
                    | "3.4"
                    | "3.5"
                    | "3.6"
                    | "3.7"
                    | "3.8"
                    | "3.9"
            ),
            "version"
        );
    }
    for kind in ["volumes", "networks"] {
        if let Some(table) = v.get(kind) {
            for (name, row) in table.as_object().context("resource")? {
                ident(name)?;
                ensure!(
                    row.is_null()
                        || row.as_object().is_some_and(|o| o.keys().all(|k| matches!(
                            k.as_str(),
                            "external"
                                | "name"
                                | "driver"
                                | "labels"
                                | "internal"
                                | "attachable"
                                | "ipam"
                        ))),
                    "resource"
                );
                if kind == "volumes" {
                    ensure!(row.get("driver").is_none_or(|v| v == "local"), "volume");
                }
            }
        }
    }
    if let Some(services) = v.get("services") {
        let services = services.as_object().context("services")?;
        ensure!(services.len() <= 64, "size");
        for (name, service) in services {
            ident(name)?;
            let o = service.as_object().context("definition")?;
            ensure!(
                o.keys().all(|k| matches!(
                    k.as_str(),
                    "image"
                        | "command"
                        | "entrypoint"
                        | "environment"
                        | "env_file"
                        | "hostname"
                        | "user"
                        | "working_dir"
                        | "ports"
                        | "expose"
                        | "volumes"
                        | "networks"
                        | "labels"
                        | "profiles"
                        | "scale"
                        | "deploy"
                        | "container_name"
                        | "stop_grace_period"
                        | "stop_signal"
                        | "restart"
                        | "init"
                        | "pull_policy"
                        | "depends_on"
                        | "read_only"
                        | "tty"
                        | "stdin_open"
                        | "platform"
                        | "healthcheck"
                        | "logging"
                        | "mem_limit"
                        | "cpus"
                        | "security_opt"
                        | "cap_drop"
                ) || k.starts_with("x-")),
                "unsupported"
            );
            if let Some(deploy) = o.get("deploy") {
                ensure!(
                    deploy
                        .as_object()
                        .is_some_and(|v| v.keys().all(|k| k == "replicas")),
                    "deploy"
                );
            }
        }
    }
    Ok(v)
}

fn env_paths(service: &Value) -> Result<Vec<&str>> {
    let Some(entries) = service.get("env_file") else {
        return Ok(vec![]);
    };
    let names = entries
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(entries));
    ensure!(names.len() <= 16, "env_file count");
    names
        .iter()
        .map(|name| {
            if let Some(p) = name.as_str() {
                return Ok(p);
            }
            let entry = name.as_object().context("env_file")?;
            ensure!(
                entry
                    .keys()
                    .all(|k| matches!(k.as_str(), "path" | "required"))
                    && entry.get("required").is_none_or(|v| v == true),
                "env format"
            );
            name["path"].as_str().context("env path")
        })
        .collect()
}

fn require_inputs(service: &Value, known: &BTreeSet<String>) -> Result<()> {
    inspect_values(service, known)?;
    let env = &service["environment"];
    if let Some(map) = env.as_object() {
        for (k, v) in map {
            ensure!(
                variable(k) && (!v.is_null() || known.contains(k)),
                "assignment"
            );
        }
    }
    if let Some(list) = env.as_array() {
        for entry in list {
            let s = entry.as_str().context("environment")?;
            let key = s.split('=').next().unwrap_or_default();
            ensure!(
                variable(key) && (s.contains('=') || known.contains(key)),
                "assignment"
            );
        }
    }
    Ok(())
}

// A profile with no containers on the node must not cause an unrelated
// service's files to be opened. Keep its declaration for the replica check.
fn restrict_files(input: &mut Value, active: &BTreeMap<String, BTreeSet<usize>>) -> Result<()> {
    for (name, row) in input["services"].as_object_mut().into_iter().flatten() {
        if !active.contains_key(name) {
            row.as_object_mut().context("service")?.remove("env_file");
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Dynamic {
    pub image: bool,
    pub ports: bool,
    pub name: bool,
    pub volumes: bool,
    pub networks: bool,
}
impl Dynamic {
    fn record(&mut self, doc: &Value) {
        // A variable can be part of a resource name as well as environment.
        // Compare resolved names here, never project those values into a view.
        let variable = |v: &Value| v.to_string().contains('$');
        self.volumes |= variable(&doc["volumes"]);
        self.networks |= variable(&doc["networks"]);
        for service in doc["services"]
            .as_object()
            .into_iter()
            .flat_map(|services| services.values())
        {
            self.image |= variable(&service["image"]);
            self.ports |= variable(&service["ports"]) || variable(&service["expose"]);
            self.name |= variable(&service["container_name"]);
            self.volumes |= variable(&service["volumes"]);
            self.networks |= variable(&service["networks"]);
        }
    }
}

pub(super) struct Bundle {
    pub folder: Directory,
    pub model: Value,
    pub dynamic: Dynamic,
}

impl Bundle {
    pub async fn load(
        selection: &Selection,
        labels: &Labels,
        active: &BTreeMap<String, BTreeSet<usize>>,
        report: &mut Report,
        stage: &mut &'static str,
    ) -> Result<Self> {
        *stage = "directory";
        let base = grant(&selection.project)?;
        let s = &selection.source;
        let path = if s.directory.is_empty() {
            labels.directory.as_str()
        } else {
            &s.directory
        };
        let mut dir = Directory::new(&base, path)?;
        *stage = "source";
        let source = dir.select(s, labels, stage)?;
        report.source = source.clone();
        *stage = "git";
        ensure!(
            !source.commit.is_empty() || !dir.exists(".git/HEAD")?,
            "specify commit"
        );
        // Validate the entire file set before reading any referenced
        // service environment. Unsupported external includes stop here.
        let mut documents = Vec::new();
        let mut dynamic = Dynamic::default();
        for name in &source.files {
            *stage = "input";
            let bytes = dir.read(name)?;
            if !source.commit.is_empty() {
                *stage = "git";
                git::check(&mut dir, &source.commit, name, &bytes).await?;
            }
            *stage = "format";
            let mut input = model_input(&bytes)?;
            restrict_files(&mut input, active)?;
            dynamic.record(&input);
            documents.push(input);
        }
        let temp = tempfile::Builder::new()
            .prefix("arivo-compose-review-")
            .tempdir()?;
        let mut cmd = program("/usr/bin/docker");
        cmd.current_dir(temp.path())
            .env("DOCKER_HOST", "unix:///nonexistent/arivo-review.sock")
            .args([
                "compose",
                "--project-directory",
                ".",
                "--project-name",
                &selection.project,
            ]);
        // Pass a private copy even when the expected input is empty, so
        // Compose never searches for an implicit .env outside this snapshot.
        let mut known = BTreeSet::new();
        if source.environment.is_empty() {
            fs::write(temp.path().join("empty.env"), [])?;
            cmd.args(["--env-file", "empty.env"]);
        }
        for (i, name) in source.environment.iter().enumerate() {
            *stage = "context-file";
            let dest = format!("context-{i}.env");
            let input = dir.read(name)?;
            *stage = "variable";
            fs::write(temp.path().join(&dest), dotenv(&input, &mut known, true)?)?;
            cmd.args(["--env-file", &dest]);
        }
        let mut profiles = BTreeSet::new();
        for p in &source.profiles {
            cmd.args(["--profile", p]);
        }
        let mut count = 0;
        for (i, mut input) in documents.into_iter().enumerate() {
            *stage = "variable";
            for key in ["name", "networks", "volumes"] {
                inspect_values(&input[key], &known)?;
            }
            if let Some(services) = input["services"].as_object_mut() {
                for (service, row) in services {
                    *stage = "profiles";
                    if let Some(p) = row.get("profiles") {
                        for n in p.as_array().context("profiles")? {
                            profiles.insert(ident(n.as_str().context("profile")?)?.to_owned());
                        }
                    }
                    *stage = "variable";
                    require_inputs(row, &known)?;
                    let mut paths = Vec::new();
                    let mut extra = known.clone();
                    for raw in env_paths(row)? {
                        *stage = "service-file";
                        let path = dir.relative(raw)?;
                        let dest = format!("service-{count}.env");
                        count += 1;
                        ensure!(count <= 64, "count");
                        let input = dir.read(&path)?;
                        *stage = "variable";
                        let copy = dotenv(&input, &mut extra, false)?;
                        fs::write(temp.path().join(&dest), copy)?;
                        report
                            .service_files
                            .entry(service.clone())
                            .or_default()
                            .push(path);
                        paths.push(dest);
                    }
                    if !paths.is_empty() {
                        row["env_file"] = json!(paths);
                    }
                }
            }
            let dest = format!("source-{i}.json");
            fs::write(temp.path().join(&dest), serde_json::to_vec(&input)?)?;
            cmd.args(["--file", &dest]);
        }
        *stage = "profiles";
        ensure!(
            source.profiles.iter().all(|p| profiles.contains(p)),
            "profile"
        );
        *stage = "format";
        // Never run up/down/pull/build, resolve image tags, or invoke a shell.
        // Relative bind paths are resolved by the verifier against the real
        // origin, not by the CLI against the temporary directory.
        cmd.args(["config", "--no-path-resolution", "--format", "json"]);
        let raw = output(&mut cmd, 24, 4 * 1024 * 1024).await?;
        let model: Value = serde_json::from_slice(&raw)?;
        ensure!(
            model["name"] == selection.project
                && model["services"]
                    .as_object()
                    .is_some_and(|v| !v.is_empty() && v.len() <= 64),
            "project"
        );
        Ok(Self {
            folder: dir,
            model,
            dynamic,
        })
    }
}

#[cfg(test)]
#[path = "../tests/cases/compose_bundle.rs"]
mod tests;
