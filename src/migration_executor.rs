//! One protected IPC stream per side of a placement. A source remains locked
//! and quiescent until the destination proves it can restore in isolation.
//! The dispatcher is private to the authenticated hub-to-agent connection.
use super::*;
use crate::{
    broker::{read_packet, write_packet},
    deploy::Change,
    util::random_token,
};
use tokio::net::UnixStream;
#[path = "migration_files.rs"]
mod files;
#[path = "migration_install.rs"]
mod install;
#[path = "migration_model.rs"]
mod model;
pub(super) use install::tree;
pub(super) use model::uncovered;
pub(crate) use model::{Request, Source, Target, check_target};
pub(crate) const PENDING: &str = "migration-pending.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    row: Snapshot,
    password: String,
    total: u64,
}

async fn send(stream: &mut UnixStream, value: impl Serialize) -> Result<()> {
    let response = serde_json::to_vec(&json!({"data":value}))?;
    tokio::time::timeout(Duration::from_secs(30), write_packet(stream, &response)).await??;
    Ok(())
}
async fn receive(stream: &mut UnixStream) -> Result<Value> {
    let bytes = tokio::time::timeout(Duration::from_secs(100), read_packet(stream))
        .await
        .map_err(|e| crate::language::Msg("server.backup.panel_lost").because(e))??;
    Ok(serde_json::from_slice(&bytes)?)
}

// The receiving server creates a new local installation. Its backup history
// must never inherit the source identity. Keep temporary transfers compatible
// with the rc.1 format, including its exact deployment fingerprint.
pub(super) fn transfer_copy(mut item: Deployment) -> Deployment {
    item.runtime.lineage.clear();
    item
}

async fn transmit(
    root: &Path,
    info: &Source,
    stream: &mut UnixStream,
    armed: &mut bool,
) -> Result<bool> {
    let item = runtime::active(root, &info.request.id)?;
    let dir = stage(root)?;
    let row = data::capture(root, &item, dir.path(), data::Purpose::Transfer).await?;
    info.check_snapshot(dir.path(), &item).await?;
    upload(root, info, stream, armed, dir, row).await
}

async fn upload(
    root: &Path,
    info: &Source,
    stream: &mut UnixStream,
    armed: &mut bool,
    dir: tempfile::TempDir,
    row: Snapshot,
) -> Result<bool> {
    let package = stage(root)?;
    let password = random_token(32);
    let repo = store::Repository::temporary(package.path(), &password, true).await?;
    ensure!(
        row.bytes <= info.limit(),
        crate::language::Msg("server.backup.increased")
    );
    let row = repo.archive(dir.path(), row).await?;
    drop(dir);
    let mut sender = files::Sender::new(&package.path().join("repo"))?;
    ensure!(
        sender.total <= info.limit(),
        crate::language::Msg("server.backup.larger")
    );
    send(
        stream,
        Ticket {
            row,
            password,
            total: sender.total,
        },
    )
    .await?;
    let mut ended = false;
    loop {
        let frame = receive(stream).await?;
        match field(&frame, "op") {
            "pull" if !ended => send(stream, sender.next()?).await?,
            "seal" if !ended => {
                send(stream, sender.finish()?).await?;
                ended = true;
            }
            "pulse" => send(stream, true).await?,
            "arm" if ended && !*armed => {
                // Only an acknowledged, isolated trial may precede the
                // irreversible decision to allow a normal start elsewhere.
                if info.request.moving {
                    let current = runtime::active(root, &info.request.id)?;
                    ensure!(
                        !current.runtime.running && current.runtime.release == info.release,
                        crate::language::Msg("server.backup.verify_source")
                    );
                    for name in info.volumes.keys() {
                        data::assert_stopped(&format!("{}_{name}", current.config.runtime()))
                            .await?;
                    }
                }
                // A failed acknowledgement may still have reached the hub.
                *armed = true;
                send(stream, true).await?;
            }
            "cancel" => return Ok(false),
            "finish" if *armed => return Ok(true),
            _ => bail!(crate::language::Msg("server.backup.order")),
        }
    }
}

async fn export(root: &Path, stream: &mut UnixStream, info: Source) -> Result<Value> {
    let current = model::inventory(root, info.request.clone()).await?;
    info.unchanged(&current)?;
    let stop = info.request.moving && info.running;
    let mut armed = false;
    let outcome = async {
        if stop {
            runtime::lifecycle_locked(root, &info.request.id, Change::Stop)
                .await
                .map_err(|e| crate::language::Msg("server.backup.source_pause").because(e))?;
        }
        transmit(root, &info, stream, &mut armed).await
    }
    .await;
    // A broken stream before arm is an abort. Once arm is sent the
    // destination may be live. Only an explicit, verified cancel may undo it.
    if info.running && (stop && matches!(outcome, Ok(false)) || outcome.is_err() && !armed) {
        runtime::lifecycle_locked(root, &info.request.id, Change::Start)
            .await
            .map_err(|e| crate::language::Msg("server.backup.resume").because(e))?;
        runtime::verify_running(&runtime::active(root, &info.request.id)?)
            .await
            .map_err(|e| crate::language::Msg("server.backup.after_restore").because(e))?;
    }
    let finished = outcome?;
    Ok(json!({"finished":finished,"source_running":info.running&&!(finished&&stop)}))
}

async fn receive_snapshot(
    root: &Path,
    stream: &mut UnixStream,
    info: &Source,
    ticket: &Ticket,
) -> Result<Option<tempfile::TempDir>> {
    let package = stage(root)?;
    let mut receiver = files::Receiver::new(&package.path().join("repo"), ticket.total)?;
    send(stream, true).await?;
    loop {
        let mut frame = receive(stream).await?;
        match field(&frame, "op") {
            "block" => {
                let block = serde_json::from_value(frame["data"].take())
                    .map_err(|e| crate::language::Msg("server.backup.packet").because(e))?;
                send(stream, receiver.append(block)?).await?;
            }
            "cancel" => return Ok(None),
            "restore" => {
                receiver.finish(text(&frame, "data")?)?;
                break;
            }
            _ => bail!(crate::language::Msg("server.backup.chunk")),
        }
    }
    let dir = stage(root)?;
    let repo = store::Repository::temporary(package.path(), &ticket.password, false).await?;
    repo.transfer_capacity(&ticket.row, info.limit()).await?;
    repo.unpack(&ticket.row, dir.path())
        .await
        .map_err(|e| crate::language::Msg("server.backup.verify_encrypted").because(e))?;
    drop(repo);
    drop(package);
    Ok(Some(dir))
}

async fn import(
    root: &Path,
    stream: &mut UnixStream,
    info: Source,
    ticket: Ticket,
    expected: Target,
) -> Result<Value> {
    info.validate()?;
    ticket.row.validate()?;
    ensure!(
        ticket.row.id == info.request.id
            && ticket.row.release == info.release
            && ticket.row.volumes.iter().eq(info.volumes.keys())
            && ticket.total <= info.limit()
            && ticket.row.bytes <= info.limit()
            && ticket.password.len() == 43
            && ticket
                .password
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        crate::language::Msg("server.backup.contents")
    );
    let available = model::destination(root, &info, false).await?;
    check_target(&expected, &available)?;
    ensure!(
        available.missing == 0,
        crate::language::Msg("server.backup.images")
    );
    let Some(dir) = receive_snapshot(root, stream, &info, &ticket).await? else {
        return Ok(json!({"cancelled":true}));
    };
    let prepared = install::check(dir.path(), &info, &ticket.row).await?;
    send(stream, json!({"ready":true,"checks":prepared.checks})).await?;
    let frame = receive(stream).await?;
    match field(&frame, "op") {
        "commit" => install::activate(root, &info, dir.path(), prepared).await,
        "cancel" => Ok(json!({"cancelled":true})),
        _ => bail!(crate::language::Msg("server.backup.new_launch")),
    }
}

pub(crate) async fn serve(
    root: &Path,
    stream: &mut UnixStream,
    operation: &str,
    mut data: Value,
) -> Result<Value> {
    let _guard = runtime::lock(root)?;
    match operation {
        "source" => {
            let query = serde_json::from_value(data)
                .map_err(|e| crate::language::Msg("server.backup.source_instance").because(e))?;
            Ok(json!(model::inventory(root, query).await?))
        }
        "destination" | "warm" => {
            let info = serde_json::from_value(data)
                .map_err(|e| crate::language::Msg("server.backup.target_settings").because(e))?;
            Ok(json!(
                model::destination(root, &info, operation == "warm").await?
            ))
        }
        "export" => {
            export(
                root,
                stream,
                serde_json::from_value(data)
                    .map_err(|e| crate::language::Msg("server.backup.check_plan").because(e))?,
            )
            .await
        }
        "import" => {
            let info = serde_json::from_value(data["source"].take())
                .map_err(|e| crate::language::Msg("server.backup.data_source").because(e))?;
            let ticket = serde_json::from_value(data["ticket"].take())
                .map_err(|e| crate::language::Msg("server.backup.id").because(e))?;
            let expected = serde_json::from_value(data["target"].take())
                .map_err(|e| crate::language::Msg("server.backup.destination").because(e))?;
            import(root, stream, info, ticket, expected).await
        }
        _ => bail!(crate::language::Msg("server.backup.step")),
    }
}

#[cfg(test)]
#[path = "../tests/cases/migration_wire.rs"]
pub(crate) mod trial;
