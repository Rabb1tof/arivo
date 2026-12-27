//! Declarative suggestions only. Never copy a repository command into a
//! profile, follow a link, load an .env file, import code, or execute a tool.
use crate::{deploy::Config, sources, util::field};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{io::Read, path::Path};

const PY_REQ: &str = "python3 -m venv .venv && .venv/bin/python -m pip install -r requirements.txt";
const PY_PROJECT: &str = "python3 -m venv .venv && .venv/bin/python -m pip install .";
const JS_LOCK: &str = "npm ci && npm run build --if-present";
const JS: &str = "npm install && npm run build --if-present";
const PY_FILES: &[&str] = &["bot.py", "worker.py", "main.py", "app.py", "server.py"];
const JS_FILES: &[&str] = &[
    "bot.js",
    "worker.js",
    "index.js",
    "app.js",
    "server.js",
    "bot.mjs",
    "worker.mjs",
    "index.mjs",
];
const WEB: &str = "web";
const WORKER: &str = "worker";
const BOT: &str = "bot";

#[derive(Serialize)]
struct Profile {
    id: &'static str,
    label: &'static str,
    reason: String,
    method: &'static str,
    build: String,
    start: String,
    mode: &'static str,
    port: u16,
}
impl Profile {
    fn new(
        id: &'static str,
        label: &'static str,
        reason: &str,
        mode: &'static str,
        build: &str,
        start: String,
    ) -> Self {
        Self {
            id,
            label,
            reason: reason.into(),
            method: "systemd",
            build: build.into(),
            start,
            mode,
            port: if mode == WEB { 8080 } else { 0 },
        }
    }
}

fn read(root: &Path, path: &str) -> String {
    let mut result = String::new();
    if let Ok(file) = sources::open(root, path, true)
        && file
            .take(128 * 1024 + 1)
            .read_to_string(&mut result)
            .is_ok()
        && result.len() <= 128 * 1024
    {
        result
    } else {
        String::new()
    }
}
fn python(file: &str, build: &str, kind: &'static str, reason: &str) -> Profile {
    let bin = if build.is_empty() {
        "python3"
    } else {
        ".venv/bin/python"
    };
    let start = if kind == "fastapi" {
        let module = file.trim_end_matches(".py");
        format!(
            r#"exec {bin} -m uvicorn {module}:app --host "${{HOST:-127.0.0.1}}" --port "$PORT""#
        )
    } else {
        format!("exec {bin} {file}")
    };
    match kind {
        "fastapi" => Profile::new("fastapi", "Python · FastAPI", reason, WEB, build, start),
        BOT => Profile::new(
            "python-bot",
            "Бот Telegram или Discord · Python",
            reason,
            BOT,
            build,
            start,
        ),
        _ => Profile::new(
            "python-worker",
            "Фоновый обработчик · Python",
            reason,
            WORKER,
            build,
            start,
        ),
    }
}
fn javascript(file: Option<&str>, lock: bool, kind: &'static str, reason: &str) -> Profile {
    let build = if lock { JS_LOCK } else { JS };
    let start = match file {
        Some(file) => format!("exec node {file}"),
        None => "exec npm start".into(),
    };
    match kind {
        BOT => Profile::new(
            "node-bot",
            "Бот Telegram или Discord · Node.js",
            reason,
            BOT,
            build,
            start,
        ),
        WORKER => Profile::new(
            "node-worker",
            "Фоновый обработчик · Node.js",
            reason,
            WORKER,
            build,
            start,
        ),
        _ => Profile::new("node", "Node.js", reason, WEB, build, start),
    }
}
fn valid_project(file: &str) -> bool {
    file.ends_with(".csproj")
        && file.len() <= 96
        && file.as_bytes()[0].is_ascii_alphanumeric()
        && !file.contains("..")
        && file
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
fn dotnet(file: &str, web: bool) -> Profile {
    let assembly = file.trim_end_matches(".csproj");
    let build = format!("dotnet publish {file} -c Release -o .arivo-publish");
    let urls = if web {
        r#" --urls "http://${HOST:-127.0.0.1}:$PORT""#
    } else {
        ""
    };
    Profile::new(
        "dotnet",
        if web {
            ".NET · ASP.NET Core"
        } else {
            ".NET · Фоновый обработчик"
        },
        file,
        if web { WEB } else { WORKER },
        &build,
        format!("exec dotnet .arivo-publish/{assembly}.dll{urls}"),
    )
}
fn site(directory: &str) -> Profile {
    // Do not publish the entire checkout, dotfiles or symlinks.
    let mut build = if directory == "." {
        String::new()
    } else {
        format!("cd {directory} && ")
    };
    build.push_str(r#"mkdir .arivo-public && find . -path '*/.*' -prune -o -type f -iregex '.*\.\(html\|css\|js\|mjs\|svg\|png\|jpe?g\|gif\|webp\|ico\|woff2?\|ttf\|avif\)' -exec cp --parents -t .arivo-public/ -- '{}' + && test -f .arivo-public/index.html"#);
    Profile::new(
        "static",
        "Статический сайт",
        &format!("{directory}/index.html"),
        WEB,
        &build,
        format!(
            r#"exec /usr/local/lib/arivo/caddy file-server --root {directory}/.arivo-public --listen "${{HOST:-127.0.0.1}}:$PORT""#
        ),
    )
}

/// A generic sample for clients. The source-specific variants are also part
/// of node.detect for clients that have permission to inspect a Git checkout.
pub fn samples() -> Value {
    json!({"profiles":[
        python("bot.py",PY_REQ,BOT,"bot.py"),python("worker.py",PY_REQ,WORKER,"worker.py"),
        python("main.py",PY_REQ,"fastapi","main.py"),javascript(None,true,WEB,"package.json"),
        javascript(None,true,BOT,"package.json"),javascript(None,true,WORKER,"package.json"),
        dotnet("Site.csproj",true),site(".")
    ]})
}

pub fn detect(root: &Path, files: &[String]) -> Value {
    let present = |name: &str| sources::open(root, name, true).is_ok();
    let mut result = vec![];
    let requirements = if files.iter().any(|f| f == "requirements.txt") {
        PY_REQ
    } else if files.iter().any(|f| f == "pyproject.toml") {
        PY_PROJECT
    } else {
        ""
    };
    let py = PY_FILES
        .iter()
        .copied()
        .filter(|name| present(name))
        .collect::<Vec<_>>();
    if let Some(first) = py.first() {
        let mut metadata = read(root, "requirements.txt").to_ascii_lowercase();
        metadata.push_str(&read(root, "pyproject.toml").to_ascii_lowercase());
        let mut bot = None;
        for file in &py {
            let text = read(root, file).to_ascii_lowercase();
            if *file == "bot.py"
                || [
                    "from telegram",
                    "import telegram",
                    "import discord",
                    "from discord",
                    "from aiogram",
                    "import telebot",
                ]
                .iter()
                .any(|m| text.contains(m))
            {
                bot = Some(*file);
            }
            if text.contains("fastapi(") && !result.iter().any(|p: &Profile| p.id == "fastapi") {
                result.push(python(file, requirements, "fastapi", file));
            }
        }
        let library = [
            "aiogram",
            "python-telegram-bot",
            "pytelegrambotapi",
            "discord.py",
            "py-cord",
        ]
        .iter()
        .any(|m| metadata.contains(m));
        if let Some(file) = bot.or_else(|| library.then_some(*first)) {
            result.push(python(file, requirements, BOT, file));
        }
        let file = if py.contains(&"worker.py") {
            "worker.py"
        } else {
            *first
        };
        result.push(python(file, requirements, WORKER, file));
    }
    if files.iter().any(|f| f == "package.json") {
        let doc = serde_json::from_str::<Value>(&read(root, "package.json")).unwrap_or_default();
        let package = &doc["dependencies"];
        let lock = present("package-lock.json") || present("npm-shrinkwrap.json");
        let files = JS_FILES
            .iter()
            .copied()
            .filter(|name| present(name))
            .collect::<Vec<_>>();
        let has_start = !field(&doc["scripts"], "start").is_empty();
        let entry = if has_start {
            None
        } else {
            files.first().copied()
        };
        if ["telegraf", "grammy", "node-telegram-bot-api", "discord.js"]
            .iter()
            .any(|k| package.get(*k).is_some())
            || files.iter().any(|f| f.starts_with("bot."))
        {
            let bot = files
                .iter()
                .copied()
                .find(|f| f.starts_with("bot."))
                .or(entry);
            result.push(javascript(bot, lock, BOT, "package.json"));
        }
        let worker = files
            .iter()
            .copied()
            .find(|f| f.starts_with("worker."))
            .or(entry);
        result.push(javascript(entry, lock, WEB, "package.json"));
        result.push(javascript(worker, lock, WORKER, "package.json"));
    }
    if let Some(file) = files.iter().find(|f| valid_project(f)) {
        let document = read(root, file);
        result.push(dotnet(file, document.contains("Microsoft.NET.Sdk.Web")));
    }
    if let Some(dir) = ["public", "dist", "."].into_iter().find(|dir| {
        if *dir == "." {
            present("index.html")
        } else {
            present(&format!("{dir}/index.html"))
        }
    }) {
        result.push(site(dir));
    }
    json!(result)
}

/// Installing the pinned file server is part of an explicit deployment
/// of the built-in static profile, never of discovery or a preview.
pub(crate) fn needs_file_server(cfg: &Config) -> bool {
    cfg.method == crate::deploy::Method::Systemd
        && !cfg.repo.is_empty()
        && cfg.template.is_empty()
        && [".", "dist", "public"].into_iter().any(|dir| {
            let profile = site(dir);
            cfg.start == profile.start && cfg.build == profile.build
        })
}

/// Only preserve commands known to be literal, reusable defaults. Arbitrary
/// commands may contain inline credentials and always require fresh input.
pub(crate) fn reusable(command: &str) -> bool {
    if command.is_empty()
        || matches!(
            command,
            PY_REQ
                | PY_PROJECT
                | JS_LOCK
                | JS
                | "npm start"
                | "exec npm start"
                | "cargo build --release"
                | "go build -o server ."
                | "exec ./server"
                | "make"
                | "exec ./app"
        )
    {
        return true;
    }
    let known = |p: Profile| p.start == command || p.build == command;
    let project = command
        .strip_prefix("dotnet publish ")
        .and_then(|s| s.split_once(' '))
        .map(|(name, _)| name.to_owned())
        .or_else(|| {
            command
                .strip_prefix("exec dotnet .arivo-publish/")
                .and_then(|s| s.split_once(".dll"))
                .map(|(name, _)| format!("{name}.csproj"))
        });
    if let Some(file) = project {
        return valid_project(&file) && (known(dotnet(&file, true)) || known(dotnet(&file, false)));
    }
    PY_FILES.iter().any(|file| {
        [PY_REQ, ""].iter().any(|deps| {
            [WORKER, "fastapi"]
                .iter()
                .any(|kind| known(python(file, deps, kind, file)))
        })
    }) || JS_FILES
        .iter()
        .any(|file| known(javascript(Some(file), true, WORKER, file)))
        || [".", "public", "dist"].iter().any(|dir| known(site(dir)))
}

pub fn check(config: &Config, data: &Value) -> Result<()> {
    let Some(mode) = data.get("delivery") else {
        return Ok(());
    };
    ensure!(
        config.method == crate::deploy::Method::Systemd
            && !config.repo.is_empty()
            && config.template.is_empty(),
        "Профиль бота доступен только для собственного кода из Git"
    );
    match mode.as_str() {
        Some("polling" | "worker") => ensure!(
            config.domains.is_empty()
                && config.port == 0
                && config.bind == 0
                && config.publish == 0
                && config.ports.is_empty()
                && config.health.is_empty()
                && config.paths.is_empty(),
            "Для фонового режима уберите домен, проверку HTTP и порты"
        ),
        Some("webhook") => ensure!(
            config.port >= 1024
                && config.publish == 0
                && !config.direct_public
                && (!config.domains.is_empty() || data["external_https"] == true),
            "Для вебхука нужен порт приложения и домен HTTPS или подтверждённый внешний HTTPS-прокси"
        ),
        _ => anyhow::bail!("Выберите фоновый режим или вебхук"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};
    #[test]
    fn recommends_without_reading_links_or_copying_file_contents() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(
            root.join("bot.py"),
            "import telegram\nraise RuntimeError('private-value')",
        )?;
        fs::write(root.join("worker.py"), "import jobs")?;
        fs::write(
            root.join("app.py"),
            "from fastapi import FastAPI\napp = FastAPI()",
        )?;
        fs::write(root.join("requirements.txt"), "aiogram\nfastapi\nuvicorn")?;
        fs::write(
            root.join("package.json"),
            r#"{"dependencies":{"discord.js":"1"},"scripts":{"start":"private-value"}}"#,
        )?;
        fs::write(root.join("package-lock.json"), "{}")?;
        fs::write(
            root.join("Site.csproj"),
            r#"<Project Sdk="Microsoft.NET.Sdk.Web"/>"#,
        )?;
        fs::create_dir(root.join("public"))?;
        fs::write(root.join("public/index.html"), "private-value")?;
        let sample = detect(
            root,
            &[
                "requirements.txt".into(),
                "package.json".into(),
                "Site.csproj".into(),
            ],
        );
        let profiles = sample.as_array().unwrap();
        for id in [
            "python-bot",
            "python-worker",
            "node-bot",
            "node",
            "fastapi",
            "dotnet",
            "static",
        ] {
            let spec = profiles.iter().find(|p| p["id"] == id).unwrap();
            assert!(!field(spec, "start").is_empty());
            assert_eq!(spec["method"], "systemd");
            if spec["mode"] == "web" {
                assert_eq!(spec["port"], 8080)
            } else {
                assert_eq!(spec["port"], 0)
            }
        }
        let site = profiles.iter().find(|p| p["id"] == "static").unwrap();
        assert!(field(site, "start").contains("public/.arivo-public"));
        let mut native: Config = serde_json::from_value(json!({
            "project":"site","instance":"prod","method":"systemd",
            "repo":"https://git.example.test/team/site.git","branch":"main",
            "build":site["build"],"start":site["start"],"port":8080
        }))?;
        native.validate()?;
        assert!(needs_file_server(&native));
        native.build.push_str(" && echo different");
        assert!(!needs_file_server(&native));
        assert!(field(site, "build").contains("-type f"));
        assert!(field(site, "build").contains("-prune"));
        assert!(
            profiles
                .iter()
                .any(|p| field(p, "start").contains("uvicorn app:app"))
        );
        assert!(
            profiles
                .iter()
                .any(|p| field(p, "start").contains("Site.dll"))
        );
        assert!(!sample.to_string().contains("private-value"));
        assert_eq!(samples()["profiles"].as_array().unwrap().len(), 8);
        let other = tempfile::tempdir()?;
        symlink(root.join("bot.py"), other.path().join("bot.py"))?;
        symlink(root.join("public"), other.path().join("public"))?;
        assert_eq!(detect(other.path(), &["-payload.csproj".into()]), json!([]));
        assert!(read(other.path(), "bot.py").is_empty());
        assert!(!reusable("exec python3 bot.py --token secret"));
        assert!(reusable("exec python3 bot.py"));
        assert!(reusable(&dotnet("Site.csproj", true).start));
        assert!(reusable(&dotnet("Site.csproj", false).build));
        assert!(!reusable(
            "exec dotnet .arivo-publish/Site.dll && unexpected"
        ));
        assert!(!reusable(
            "dotnet publish -option.csproj -c Release -o .arivo-publish"
        ));
        Ok(())
    }
    #[test]
    fn bot_polling_and_webhook_have_distinct_publication_requirements() -> Result<()> {
        let mut cfg: Config = serde_json::from_value(
            json!({"project":"demo","instance":"prod","repo":"https://git.example.test/team/bot.git",
            "method":"systemd","branch":"main","start":"exec python3 bot.py"}),
        )?;
        let polling = json!({"delivery":"polling"});
        let hook = json!({"delivery":"webhook"});
        cfg.validate()?;
        check(&cfg, &polling)?;
        check(&cfg, &json!({"delivery":"worker"}))?;
        assert!(check(&cfg, &hook).is_err());
        assert!(check(&cfg, &json!({"delivery":"other"})).is_err());
        cfg.port = 8080;
        assert!(check(&cfg, &polling).is_err());
        assert!(check(&cfg, &hook).is_err());
        check(&cfg, &json!({"delivery":"webhook","external_https":true}))?;
        cfg.domains.push("bot.example.test".into());
        check(&cfg, &hook)?;
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn static_build_does_not_publish_dotfiles_symlinks_or_private_sources() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let site_dir = dir.path().join("public");
    std::fs::create_dir_all(site_dir.join(".hidden"))?;
    std::fs::create_dir_all(site_dir.join("css"))?;
    for name in [
        "index.html",
        "css/main.css",
        ".env",
        ".hidden/test.js",
        "secret.py",
        ".secret.js",
    ] {
        std::fs::write(site_dir.join(name), name)?;
    }
    std::os::unix::fs::symlink(site_dir.join(".env"), site_dir.join("link.html"))?;
    // Run the fixed build rule in a fixture, never a command from a repository.
    let result = std::process::Command::new("/bin/sh")
        .args(["-ec", &site("public").build])
        .current_dir(dir.path())
        .status()?;
    assert!(result.success());
    let published = site_dir.join(".arivo-public");
    assert!(published.join("index.html").exists());
    assert!(published.join("css/main.css").exists());
    for name in [
        ".env",
        ".hidden/test.js",
        "secret.py",
        ".secret.js",
        "link.html",
    ] {
        assert!(!published.join(name).exists());
    }
    Ok(())
}
