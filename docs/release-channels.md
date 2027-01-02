<a id="обновление-панели-и-агентов"></a>

# Update the panel and agents

<!-- arivo-languages -->
**English** · [Русский](release-channels.ru.md)
<!-- /arivo-languages -->

1. Open **About → Update Arivo · panel and agents** or **Maintenance → Updates → Update Arivo**. The `#updates/panel` page shows the current version, channel, history and status of each node.
2. Select **Prereleases** to check for published preview builds. A version marked **Prerelease** may contain bugs. For stable versions only, choose **Stable releases**.
3. Review the version number and changes. If a new version is available, select the nodes you want. Confirm installation of the specified version. Scheduled checks and channel selection alone install nothing.
4. Wait for the queue to finish. Arivo updates the selected panel first, then agents one at a time. An error stops the queue. Check the node before retrying. To restore the saved previous panel build, use the separate rollback action.

In 0.19.0-rc.1, history follows your account language. If a translation is missing or fails verification, the panel can show verified English notes labeled for that same version. Switching languages keeps the channel and starts no update. [Panel and delivery languages](languages.md).

<a id="если-обновление-не-предлагается"></a>

## If no update is offered

- **Pinned version** applies on the server where you ran the installer. If panel and agent are pinned to different prereleases, select **Prereleases** on the panel. Wait for the check, verify the proposed version and confirm the selected nodes. Each server retains its original installer channel.
- For an agent older than 0.11.0, first use the signed installer for the desired release in `agent` mode. Pinning the panel to a newer tag leaves older agent capabilities unchanged. If a channel switch leaves an interrupted queue, check versions and start a fresh plan.
- Servers with a custom source retain **Installation channel**. Make sure the agent mirror has the exact selected signed package for its architecture. If the agent source lacks **Prereleases**, the panel excludes it from this queue. Use the installation channel or update through the custom source.
- Before adding an agent to a prerelease queue, the panel asks older connected agents that permit updates about channel support. If details are unavailable, check connectivity and repeat the check. Other nodes remain selectable.
- On a machine running a prerelease, **Stable releases** offers installation when a newer stable version appears. Switching channels performs no rollback.
- For a custom installation source, available channels depend on its settings. The panel cannot accept an arbitrary download URL.
- Channel selection first appeared in 0.11.0. To move an older panel or agent to a prerelease, use the signed installer from the desired [Arivo release](https://github.com/Rabb1tof/arivo/releases). Keep your current role and launch mode. To allow later remote agent updates, grant update management on both ends of the connection.

<a id="проверка-и-разрешения"></a>

## Verification and permissions

The panel distinguishes the installation channel (`installed`), official stable (`stable`) and prerelease (`prerelease`). For official prereleases, Arivo looks for marked prereleases with complete files for the platform. It skips drafts and builds missing required files. Before installation, the executor rechecks signature, platform and exact version. If a new check returns another version, refresh and confirm your choice again.

For [API and MCP](automation.md), use the updates area. Request the available actions and nodes first. Below are sample bodies for `POST /api/v1/control/panel/{action}`. For changes, supply a new UUID in `Idempotency-Key` or `request_id`. Delegated channel changes and installations still require human approval. Wait for a decision before proceeding.

| Action | Request body | Result |
| --- | --- | --- |
| `release` | `{}` | Current version, channel, nodes and queue |
| `release-track` | `{"track":"prerelease"}` | Save channel without installation |
| `check-release` | `{}` | Check selected channel |
| `start-release` | `{"ids":["local"],"track":"prerelease","version":"0.20.0-rc.3","accept_prerelease":true}` | Start only for the selected node and verified version |
| `retry-release` | `{"plan_id":"plan UUID","generation":2,"step":0,"server":"local","version":"0.20.0-rc.3","track":"prerelease","accept_prerelease":true}` | Retry only the verified step |

Substitute the actual checked version and authorized node IDs. Stable releases need no separate prerelease consent. The corresponding MCP operations are `panel_release`, `panel_release_track`, `panel_check_release`, `panel_start_release` and `panel_retry_release`.

For a retry, request `release` again. Use `plan.id`, `plan.generation`, `plan.version` and `plan.track`. Steps are numbered from zero. `server` identifies the server for this step. A queue change blocks the retry before launch.

<a id="переход-на-0200-rc3"></a>

## Upgrade to 0.20.0-rc.3

1. Finish any SSH trial or pending recovery on the selected server. Verify an independent console login and back up your configuration, panel database and app data. For versions before 0.20, review the [image, volume and route precautions](#upgrade-to-0200-rc1).
2. Select **Prereleases** and check `0.20.0-rc.3`, or use [the installer from this release](https://github.com/Rabb1tof/arivo/releases/tag/v0.20.0-rc.3) with the existing installation mode. Update the panel first, then each agent and executor. Older servers may show the mismatch without offering a correction. The upgrade keeps existing SSH, Fail2ban and firewall settings.
3. Check **Servers → SSH access**. Compare the listening port, OpenSSH and Fail2ban on each server. [Review the changes and recovery steps](ssh.md#change-the-ssh-port) before applying a correction. Do not remove your old access until you have verified a fresh sign-in.
4. Verify [Dashboard access](proxy.md#view-traefik-dashboard) and existing sites on managed Traefik servers. In **Integrations**, check the language and time zone of each recipient. Scheduled times stay the same. Queued notifications retain their text. An upgrade notice can still come from the older panel.

Check `sudo arivo update status` before a binary rollback. The [compatibility limits from rc.1](#upgrade-to-0200-rc1) still apply. Reverting the application does not undo a confirmed SSH port or Fail2ban change. Keep the confirmed settings and check the active listener after any rollback.

<a id="переход-на-0200-rc2"></a>

## Upgrade to 0.20.0-rc.2

1. Back up the configuration, panel database and app data. Verify recovery access. If upgrading from before 0.20, also review the [image, volume and route precautions](#upgrade-to-0200-rc1).
2. Select **Prereleases** and verify `0.20.0-rc.2`, or use [the installer from this release](https://github.com/Rabb1tof/arivo/releases/tag/v0.20.0-rc.2) with your existing installation mode. Update the panel first, then agents and executors. Each server uses the new SSH journal lookup after its own upgrade. Leave existing access and alert settings in place.
3. Check sign-in, permissions, the active server and recent SSH events. On a server with SSH alerts enabled, compare CPU over similar intervals with similar activity. Check the executor and its children as well as the panel process.
4. Open **Overview → Quick actions → Update Arivo** to review installed versions. A notice offering this very upgrade can still come from the older panel. New checks use the updated messages once the panel is upgraded. Existing queued messages retain their text and language.

This patch introduces no new permissions or database migration. For a binary rollback, review `sudo arivo update status` first. The [compatibility limits from rc.1](#upgrade-to-0200-rc1) still apply when going back to older versions.

<a id="переход-на-0200-rc1"></a>

## Upgrade to 0.20.0-rc.1

1. Use a test server. Back up the configuration, panel database and app data independently. Verify a recovery login. Record your versions, installation modes and the output of `sudo arivo settings --show` on each server.
2. Select **Prereleases** and verify `0.20.0-rc.1`, or use [the installer for this tag](https://github.com/Rabb1tof/arivo/releases/tag/v0.20.0-rc.1) after publication. Update the panel first, then each agent and executor. Check sign-in, connections, permissions and existing sites after each step.
3. Existing template instances keep their images. Review the [selected tag and related services](templates.md#image-tags) on each instance before changing them. Check the backup and the application's migration instructions. A new image may change stored data irreversibly. A scheduled check installs nothing.
4. For [managed Traefik](proxy.md#traefik-routes-on-one-server), check the panel domain and the existing rules. Dashboard is optional and starts off. To route to an external service, the local administrator must enable `network` and `route-targets` and the owner must allow one service port. This does not grant service management. Confirm both the website and client before retiring an old route.

After an interrupted change, check the original request and the running service before trying again. For a binary rollback, use `sudo arivo update status` and review the reported blockers. Older versions cannot use explicit image tags on the current or previous app release, template version records for retained volumes, new Traefik editor rules, routing grants, Dashboard settings or new permission names. Keep the current version if you need that state. An app rollback can restore its original images, but reversing a data migration may require a verified backup.

<a id="переход-на-0190-rc1"></a>

## Upgrade to 0.19.0-rc.1

Back up the panel configuration and database independently. After publication, check that **Prereleases** offers `0.19.0-rc.1` or use [the installer for this tag](https://github.com/Rabb1tof/arivo/releases/tag/v0.19.0-rc.1). Update the panel first, then agents and executors. Compare the output of `sudo arivo settings --show` on each server before and after the upgrade.

The permission file still uses `schema=4` as in 0.18.1-rc.2. Manual rollback replaces only the executable and keeps the current database, settings and permissions. If the previous build cannot read a saved permission name, Arivo refuses rollback before stopping the service. [Check compatibility and verify the upgrade](review-0.19-rc1.md).

Before rolling back to a build older than 0.19, Arivo also checks the SSH configuration. The previous build cannot read an Arivo block that sets `publickey` or `key_only`, even after key sign-in is turned back on. A custom port alone does not prevent rollback. If compatibility is unconfirmed, keep the current build and the working SSH settings. Check `sudo arivo update status` on the server.

<a id="переход-на-0181-rc2"></a>

## Upgrade to 0.18.1-rc.2

Keep an independent backup of the panel configuration and database. To reproduce this upgrade, use the [0.18.1-rc.2 installer](https://github.com/Rabb1tof/arivo/releases/tag/v0.18.1-rc.2). Update the panel first, then agents and executors. The local permission format changed. Built-in manual rollback to 0.18.1-rc.1 is unavailable. [Check permissions, system operations and backups](review-0.18.1-rc2.md).

<a id="переход-на-0181-rc1"></a>

## Upgrade to 0.18.1-rc.1

Version 0.18.1-rc.1 changed the backup index format. Built-in manual rollback to 0.18.0-rc.2 is blocked. [0.18.1-rc.1 checklist](review-0.18.1.md).

<a id="переход-на-0180"></a>

## Upgrade to 0.18.0

[Upgrade to rc.2 and required schedule review](review-0.18-rc2.md) · [Changes in rc.1](review-0.18.md)

- The **Prereleases** channel offers the latest suitable build. To reproduce an upgrade to 0.18.0-rc.2 in a test environment, use [that release’s installer](https://github.com/Rabb1tof/arivo/releases/tag/v0.18.0-rc.2). Update the panel first and then the agents. Some operations, including backup checks and SSH changes, remain unavailable on older agents until upgrade.
- Check `sudo arivo settings --show` on every server. Existing permissions persist. [System file cleanup and advanced SSH capabilities](server-permissions.md) require an explicit local choice when previously unavailable.
- Open each [backup schedule](backups.md) created before rc.2. These schedules lack a link to a specific app installation. Review the target, storage and downtime conditions, then save the job. Active schedules start working after save. For paused jobs, select **Resume** separately.
- The rc.1 to rc.2 transition changes permission and data storage formats. Manual rollback to rc.1 is blocked. Emergency recovery after startup failure works independently. After an interrupted switch, wait for the service to start and run `sudo arivo update status`. The panel offers manual rollback only after verifying the program and file bundle.

<a id="переход-на-0170"></a>

## Upgrade to 0.17.0

Versions 0.15 and 0.16 were intermediate milestones without installable releases. For a direct upgrade, keep a protected external backup of server configuration and data. Before 0.17, old emergency rollback code could affect restic storage settings. To use the corrected mechanism on the first transition, choose the signed installer specifically for 0.17.0 and keep your current role and mode.

Create an agent invitation in **Servers**. The official installer appears after verifying the exact tag and files for both architectures. If verification is unavailable or you use a custom source, install the same signed release from a trusted source. Then run `sudo arivo join` with the flags from the invitation.

When changing versions through the installer, select the current launch method. Wait for owner sign-in and verify instances. Then, if necessary, run `sudo arivo install --native` or `sudo arivo install --docker`. Changing mode and version together is blocked before shutdown.

Manual rollback replaces only the program. It requires matching data formats, verified compatibility and the previous binary’s checksum. Without the compatibility marker you cannot select an older version. Access settings, jobs and agent registration stay current.

Once you upgrade to a build protecting incomplete backup history, manual rollback to the original 0.18.0-rc.2 is blocked. The old build cannot read the new local index markers. Update executors and agents on backup nodes too.

After losing a node response, the panel checks the same attempt for up to five minutes without automatically repeating installation. After an interrupted emergency rollback, check the service and run `sudo arivo update status`. If reconciliation remains incomplete, securely preserve `update-switch.json`, the `previous` and `update-*` directories in `/var/lib/arivo-executor` and the panel data. Keep the switch marker and leave a running service’s database untouched. Establish which version is running and whether recovery completed first.

For startup failures, emergency recovery uses a snapshot taken after stopping the previous service. If shutdown of the new service is unconfirmed, Arivo leaves live panel files untouched. Check `sudo arivo update status` and the service journal. The emergency snapshot lives in `/var/lib/arivo-executor/update-recovery`. Earlier saved snapshots may have an ID suffix. The `/var/lib/arivo-executor/recovery` directory contains restic data and possibly an older emergency backup. Keep it until manual verification. All these directories contain confidential information.

<a id="прерванный-возврат-при-переустановке"></a>

### Interrupted rollback during reinstall

Upgrading to a build with `dpkg-recovery` changes the local permission format. Built-in rollback to the initial 0.18.1-rc.1 is unavailable, including for agents. The new build reads older permission files without automatically granting this permission. [How to enable it](server-permissions.md).

If the installer cannot verify startup of a new version, Arivo keeps the previous installation bundle until data, service definitions and the program are restored. Until recovery finishes, systemd must not start the panel or agent. This includes a panel running in Docker.

1. Check `sudo arivo update status` and the service journal. Securely back up directories `/etc/arivo` and `/var/lib/arivo`, file `/var/lib/arivo-executor/update-switch.json` and the `reinstall-*/before` or `update-recovery` bundle in the same executor directory. Preserve the marker and temporary systemd startup condition.
2. If the status identifies interrupted reinstall rollback, verify the service is stopped. Check the program, settings, permissions, database and WAL against the bundle. Keep administrator edits separately. A change to `permissions.json` or service files stops recovery. Resolve discrepancies in line with the server access policy before continuing.
3. To resume this specific recovery, the local administrator runs `sudo arivo recover-reinstall`. If the previous program is already restored and lacks this command, use the verified binary from the release that ran the reinstall. Check its signature before execution. After recovery, verify service status, sign-in and permissions.

If **self-update** was interrupted on the first upgrade from 0.18.0-rc.2, check `sudo arivo update status`. Arivo compares the running program to the intended one and checks the emergency bundle. If older records leave uncertainty about incomplete data recovery, manual rollback and subsequent updates remain blocked. Use `recover-reinstall` only to recover after invoking the installer.
