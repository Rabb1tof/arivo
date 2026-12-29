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
        let gz = ext != "webp";
        let target = out.join("site").join(&name);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut bytes = fs::read(path).unwrap();
        if name == "index.html" {
            bytes = String::from_utf8(bytes)
                .unwrap()
                .replace("__ARIVO_RELEASE__", env!("CARGO_PKG_VERSION"))
                .into_bytes();
        }
        if gz {
            let mut z = GzEncoder::new(Vec::new(), Compression::best());
            z.write_all(&bytes).unwrap();
            bytes = z.finish().unwrap();
        }
        fs::write(&target, bytes).unwrap();
        entries.push(format!(
            "{name:?} => Some(({mime:?},{gz},include_bytes!({target:?}) as &'static [u8])),"
        ));
    }
}
fn main() {
    println!("cargo:rerun-if-changed=web");
    println!("cargo:rerun-if-changed=proto/agent.proto");
    let out = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut entries = Vec::new();
    add_assets(Path::new("web"), &out, &mut entries);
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
