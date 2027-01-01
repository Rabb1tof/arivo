use flate2::{Compression, write::GzEncoder};
use std::{env, fs, io::Write, path::Path};

fn add_assets(dir: &Path, out: &Path, entries: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            add_assets(&path, out, entries);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let mime = match ext {
            "js" => "text/javascript; charset=utf-8",
            "css" => "text/css; charset=utf-8",
            "html" => "text/html; charset=utf-8",
            "svg" => "image/svg+xml",
            "webp" => "image/webp",
            _ => continue,
        };
        let name = path
            .strip_prefix("web")
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        emit(&path, &name, mime, ext != "webp", out, entries);
    }
}

fn compress(bytes: &[u8]) -> Vec<u8> {
    let mut z = GzEncoder::new(Vec::new(), Compression::best());
    z.write_all(bytes).unwrap();
    z.finish().unwrap()
}

fn emit(path: &Path, name: &str, mime: &str, gz: bool, out: &Path, entries: &mut Vec<String>) {
    let target = out.join("site").join(name);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    let mut bytes = fs::read(path).unwrap();
    if name == "index.html" {
        bytes = String::from_utf8(bytes)
            .unwrap()
            .replace("__ARIVO_RELEASE__", env!("CARGO_PKG_VERSION"))
            .into_bytes();
    }
    if gz {
        bytes = compress(&bytes);
    }
    fs::write(&target, bytes).unwrap();
    entries.push(format!(
        "{name:?} => Some(({mime:?},{gz},include_bytes!({target:?}) as &'static [u8])),"
    ));
}

fn add_languages(out: &Path, entries: &mut Vec<String>) {
    let result = std::process::Command::new("python3")
        .args(["-I", "-B", "tools/i18n.py", "bundle", "--with-notes"])
        .output()
        .expect("Install Python 3 to validate the Arivo language data");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let listing = String::from_utf8(result.stdout).unwrap();
    let mut files = listing.lines();
    let version = files.next().expect("Missing language revision");
    assert!(version.len() == 24 && version.bytes().all(|b| b.is_ascii_hexdigit()));
    println!("cargo:rustc-env=ARIVO_CATALOG_VERSION={version}");
    let notice = "i18n/UNICODE-LICENSE.txt";
    emit(
        Path::new(notice),
        notice,
        "text/plain; charset=utf-8",
        true,
        out,
        entries,
    );
    let mut histories = Vec::new();
    for file in files {
        if let Some(stem) = file.strip_suffix(".md") {
            let tag = if stem == "CHANGELOG" {
                "en"
            } else {
                stem.strip_prefix("CHANGELOG.").unwrap()
            };
            assert!(!tag.is_empty() && tag.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'));
            println!("cargo:rerun-if-changed={file}");
            let target = out.join(format!("{file}.gz"));
            fs::write(&target, compress(&fs::read(file).unwrap())).unwrap();
            histories.push(format!("({tag:?},include_bytes!({target:?}) as &[u8]),"));
            continue;
        }
        assert!(
            file.ends_with(".json")
                && file.split('/').all(|part| !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
        );
        let name = if file == "registry.json" {
            format!("i18n/{file}")
        } else {
            format!("i18n/{version}/{file}")
        };
        emit(
            &Path::new("i18n").join(file),
            &name,
            "application/json; charset=utf-8",
            true,
            out,
            entries,
        );
    }
    fs::write(
        out.join("release_text.rs"),
        format!("&[{}]", histories.join("\n")),
    )
    .unwrap();
}

fn main() {
    println!("cargo:rerun-if-changed=web");
    println!("cargo:rerun-if-changed=i18n");
    println!("cargo:rerun-if-changed=tools/i18n.py");
    println!("cargo:rerun-if-changed=tools/installer_catalog.py");
    println!("cargo:rerun-if-changed=packaging");
    println!("cargo:rerun-if-changed=proto/agent.proto");
    let out = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut entries = Vec::new();
    add_assets(Path::new("web"), &out, &mut entries);
    add_languages(&out, &mut entries);
    let installer = std::process::Command::new("python3")
        .args(["-I", "-B", "tools/installer_catalog.py", "build"])
        .status()
        .expect("Install Python 3 to generate offline installer messages");
    assert!(installer.success(), "Invalid installer catalog");
    entries.sort();
    fs::write(
        out.join("assets.rs"),
        format!("match path {{ {} _=>None }}", entries.join("\n")),
    )
    .unwrap();
    let mut config = tonic_prost_build::Config::new();
    config.protoc_executable(protoc_bin_vendored::protoc_bin_path().unwrap());
    tonic_prost_build::configure()
        .compile_with_config(config, &["proto/agent.proto"], &["proto"])
        .unwrap();
}
