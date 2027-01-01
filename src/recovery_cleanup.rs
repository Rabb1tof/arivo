//! Only resources attributable to the private trial receipt may be removed.
//! Listing each kind distinguishes confirmed absence from a Docker failure.
use super::*;

const LABEL: &str = "io.arivo.trial";
const PROJECT: &str = "com.docker.compose.project";

#[derive(Default)]
struct Inventory {
    containers: BTreeSet<String>,
    networks: BTreeSet<String>,
    volumes: BTreeSet<String>,
    tags: BTreeMap<String, String>,
}

impl Inventory {
    fn empty(&self) -> bool {
        self.containers.is_empty()
            && self.networks.is_empty()
            && self.volumes.is_empty()
            && self.tags.is_empty()
    }

    async fn read(key: &str, run: &impl AsyncFn(&[&str]) -> Result<String>) -> Result<Self> {
        let project = format!("label={PROJECT}={key}");
        let names = format!("name={key}_");
        let containers =
            run(&["ps", "--all", "--quiet", "--no-trunc", "--filter", &project]).await?;
        let networks = run(&["network", "ls", "--quiet", "--no-trunc", "--filter", &names]).await?;
        let volumes = run(&["volume", "ls", "--quiet", "--filter", &names]).await?;
        let images = run(&[
            "image",
            "ls",
            "--no-trunc",
            "--format",
            "{{.Repository}}:{{.Tag}}|{{.ID}}",
            "--filter",
            &format!("reference={key}:*"),
        ])
        .await?;
        let mut tags = BTreeMap::new();
        for line in images.lines() {
            let (tag, id) = line
                .split_once('|')
                .ok_or(crate::language::Msg("server.backup.docker_images"))?;
            ensure!(
                crate::versions::image_id(id)
                    && tags.insert(tag.to_string(), id.to_string()).is_none(),
                crate::language::Msg("server.backup.ambiguous")
            );
        }
        ensure!(
            containers.lines().chain(networks.lines()).all(valid_hash),
            crate::language::Msg("server.backup.resource_ids")
        );
        Ok(Self {
            containers: containers.lines().map(str::to_owned).collect(),
            networks: networks.lines().map(str::to_owned).collect(),
            volumes: volumes.lines().map(str::to_owned).collect(),
            tags,
        })
    }

    // Before changing anything, validate even the objects scheduled for
    // removal last. Older kept trials did not record pinned image IDs.
    // Bind their tags to surviving containers and persist that evidence
    // before removing the containers on this attempt.
    async fn check(
        &self,
        trial: &mut Trial,
        run: &impl AsyncFn(&[&str]) -> Result<String>,
    ) -> Result<()> {
        let key = &trial.key;
        let owns = |labels: &Value| labels[PROJECT] == *key && field(labels, LABEL) == trial.marker;
        for id in &self.containers {
            let details = run(&[
                "container",
                "inspect",
                "--format",
                "{{.Image}}|{{.Config.Image}}|{{json .Config.Labels}}",
                id,
            ])
            .await?;
            let mut fields = details.splitn(3, '|');
            let pin = fields.next().unwrap_or_default();
            let tag = fields.next().unwrap_or_default();
            let labels: Value = serde_json::from_str(fields.next().unwrap_or_default())?;
            ensure!(
                owns(&labels)
                    && crate::versions::image_id(pin)
                    && trial.tags.iter().any(|name| name == tag),
                crate::language::Msg("server.backup.temp_container_owner")
            );
            if trial.marker.is_empty() {
                trial
                    .pins
                    .entry(tag.to_owned())
                    .or_insert_with(|| pin.to_owned());
            }
            ensure!(
                trial.pins.get(tag).is_some_and(|expected| expected == pin),
                crate::language::Msg("server.backup.temp_image")
            );
        }
        for id in &self.networks {
            let raw = run(&["network", "inspect", "--format", "{{json .}}", id]).await?;
            let row: Value = serde_json::from_str(&raw)?;
            ensure!(
                owns(&row["Labels"])
                    && row["Name"] == format!("{key}_default")
                    && row["Internal"] == true
                    && row["Labels"]["com.docker.compose.network"] == "default"
                    && row["Containers"].as_object().is_none_or(|members| members
                        .keys()
                        .all(|member| self.containers.contains(member))),
                crate::language::Msg("server.backup.temp_network")
            );
        }
        for name in &self.volumes {
            let raw = run(&["volume", "inspect", "--format", "{{json .}}", name]).await?;
            let row: Value = serde_json::from_str(&raw)?;
            ensure!(
                trial.volumes.contains(name) && owns(&row["Labels"]),
                crate::language::Msg("server.backup.temp_owner")
            );
            let (stamp, _) = crate::uninstall::volume_identity(&row, key, name)?;
            ensure!(
                *trial
                    .stamps
                    .entry(name.clone())
                    .or_insert_with(|| stamp.clone())
                    == stamp,
                crate::language::Msg("server.backup.temp_replaced")
            );
        }
        for (tag, pin) in &self.tags {
            ensure!(
                trial.pins.get(tag) == Some(pin),
                crate::language::Text {
                    key: "server.checks.tag",
                    args: serde_json::json!({"tag": tag.to_string()})
                }
            );
        }
        Ok(())
    }
}

pub(super) async fn ensure_empty(
    key: &str,
    run: impl AsyncFn(&[&str]) -> Result<String>,
) -> Result<()> {
    ensure!(
        Inventory::read(key, &run).await?.empty(),
        crate::language::Msg("server.backup.trial_name")
    );
    Ok(())
}

pub(super) async fn cleanup(
    work: &Path,
    trial: &mut Trial,
    run: impl AsyncFn(&[&str]) -> Result<String>,
) -> Result<()> {
    if !trial.cleanup_pending {
        trial.cleanup_pending = true;
        trial.save(work)?;
    }
    let found = Inventory::read(&trial.key, &run).await?;
    found.check(trial, &run).await?;
    trial.save(work)?;
    for id in &found.containers {
        run(&["container", "rm", "--force", "--volumes", id]).await?;
    }
    for id in &found.networks {
        run(&["network", "rm", id]).await?;
    }
    // Volumes and tags are addressed by reusable names. Revalidate each
    // binding after stopping the containers and immediately before removal.
    for name in &found.volumes {
        let raw = run(&["volume", "inspect", "--format", "{{json .}}", name]).await?;
        let row: Value = serde_json::from_str(&raw)?;
        let (stamp, _) = crate::uninstall::volume_identity(&row, &trial.key, name)?;
        ensure!(
            field(&row["Labels"], LABEL) == trial.marker && trial.stamps.get(name) == Some(&stamp),
            crate::language::Msg("server.backup.temp_replaced")
        );
        run(&["volume", "rm", name]).await?;
    }
    for (tag, pin) in &found.tags {
        ensure!(
            run(&["image", "inspect", "--format", "{{.Id}}", tag]).await? == *pin,
            crate::language::Msg("server.backup.temp_tag")
        );
        run(&["image", "rm", "--no-prune", tag]).await?;
    }
    ensure!(
        Inventory::read(&trial.key, &run).await?.empty(),
        crate::language::Msg("server.backup.remaining")
    );
    crate::uninstall::purge_tree(work)
}

#[cfg(test)]
#[path = "../tests/cases/recovery_cleanup.rs"]
mod tests;
