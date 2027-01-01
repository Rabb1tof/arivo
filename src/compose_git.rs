//! Verify a checked-out revision locally. Do not invoke hooks, read git
//! credentials/configuration, follow alternates, or fetch missing objects.
//! For packed repositories expose only checked pack/index pairs in a private
//! bare repository. Do not pass an untrusted work tree to Git.
use super::*;
use sha1::{Digest, Sha1};

async fn packed(dir: &Directory, id: &str, kind: &str) -> Result<Vec<u8>> {
    use std::os::{fd::AsRawFd, unix::fs::symlink};
    let packs = opened(&dir.handle, ".git/objects/pack", OFlags::DIRECTORY)?;
    let base = tempfile::Builder::new()
        .prefix("arivo-revision-")
        .tempdir()?;
    let root = base.path();
    let pack = root.join("objects/pack");
    fs::create_dir_all(&pack)?;
    fs::create_dir(root.join("refs"))?;
    fs::write(root.join("HEAD"), format!("{id}\n"))?;
    let mut handles = Vec::new();
    for (i, entry) in fs::read_dir(format!("/proc/self/fd/{}", packs.as_raw_fd()))?.enumerate() {
        ensure!(i < 128, "large pack directory");
        let entry = entry?;
        let name = entry.file_name();
        let Some(hash) = name
            .to_str()
            .and_then(|n| n.strip_prefix("pack-"))
            .and_then(|n| n.strip_suffix(".idx"))
        else {
            continue;
        };
        ensure!(
            hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && handles.len() < 32,
            "pack"
        );
        for suffix in ["pack", "idx"] {
            let leaf = format!("pack-{hash}.{suffix}");
            let f = opened(&packs, &leaf, OFlags::RDONLY)?;
            let info = f.metadata()?;
            ensure!(
                info.nlink() == 1 && info.mode() & 0o444 != 0 && info.len() <= 1024 * 1024 * 1024,
                "pack"
            );
            symlink(
                format!("/proc/{}/fd/{}", std::process::id(), f.as_raw_fd()),
                pack.join(&leaf),
            )?;
            handles.push(f);
        }
    }
    ensure!(!handles.is_empty(), "no pack");
    let mut cmd = program("/usr/bin/git");
    cmd.current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["--no-replace-objects", "--git-dir=.", "cat-file", kind, id]);
    let bytes = output(&mut cmd, 6, FILE_LIMIT as usize).await?;
    let mut raw = format!("{kind} {}\0", bytes.len()).into_bytes();
    raw.extend_from_slice(&bytes);
    Ok(raw)
}

async fn object(dir: &mut Directory, id: &str, kind: &str) -> Result<Vec<u8>> {
    ensure!(
        id.len() == 40 && id.bytes().all(|c| c.is_ascii_hexdigit()),
        "object"
    );
    let path = format!(".git/objects/{}/{}", &id[..2], &id[2..]);
    let mut raw = if dir.exists(&path)? {
        let file = dir.read(&path)?;
        let mut raw = Vec::new();
        flate2::read::ZlibDecoder::new(file.as_slice())
            .take(FILE_LIMIT + 129)
            .read_to_end(&mut raw)?;
        raw
    } else {
        packed(dir, id, kind).await?
    };
    let end = raw.iter().position(|b| *b == 0).context("git header")?;
    ensure!(
        raw.len() <= FILE_LIMIT as usize + 128
            && end <= 80
            && raw[..end] == *format!("{kind} {}", raw.len() - end - 1).as_bytes()
            && data_encoding::HEXLOWER.encode(&Sha1::digest(&raw)) == id,
        "git type"
    );
    Ok(raw.split_off(end + 1))
}
fn child(tree: &[u8], name: &str, directory: bool) -> Result<String> {
    let mut bytes = tree;
    while !bytes.is_empty() {
        let end = bytes.iter().position(|b| *b == 0).context("entry")?;
        let (mode, key) = std::str::from_utf8(&bytes[..end])?
            .split_once(' ')
            .context("name")?;
        let raw = bytes.get(end + 1..end + 21).context("oid")?;
        if key == name {
            ensure!(
                if directory {
                    mode == "40000"
                } else {
                    matches!(mode, "100644" | "100755")
                },
                "mode"
            );
            return Ok(data_encoding::HEXLOWER.encode(raw));
        }
        bytes = &bytes[end + 21..];
    }
    bail!("untracked")
}
pub(super) async fn check(
    dir: &mut Directory,
    revision: &str,
    name: &str,
    bytes: &[u8],
) -> Result<()> {
    let head = String::from_utf8(dir.read(".git/HEAD")?)?;
    let value = if let Some(reference) = head.trim().strip_prefix("ref: refs/heads/") {
        safe_file(reference)?;
        let branch = format!("refs/heads/{reference}");
        let loose = format!(".git/{branch}");
        if dir.exists(&loose)? {
            String::from_utf8(dir.read(&loose)?)?
        } else {
            let list = String::from_utf8(dir.read(".git/packed-refs")?)?;
            let mut matching = list
                .lines()
                .filter_map(|line| line.split_once(' '))
                .filter(|(_, r)| *r == branch);
            let oid = matching.next().context("missing ref")?.0.to_owned();
            ensure!(matching.next().is_none(), "duplicate");
            oid
        }
    } else {
        head
    };
    ensure!(revision == value.trim(), "head changed");
    let commit = object(dir, revision, "commit").await?;
    let mut id = std::str::from_utf8(commit.split(|c| *c == b'\n').next().context("header")?)?
        .strip_prefix("tree ")
        .context("tree")?
        .to_owned();
    let mut parts = name.split('/').peekable();
    while let Some(file) = parts.next() {
        let tree = object(dir, &id, "tree").await?;
        id = child(&tree, file, parts.peek().is_some())?;
    }
    let mut blob = Sha1::new();
    blob.update(format!("blob {}\0", bytes.len()));
    blob.update(bytes);
    ensure!(
        data_encoding::HEXLOWER.encode(&blob.finalize()) == id,
        "file changed"
    );
    Ok(())
}
