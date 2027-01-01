<a id="перенести-или-скопировать-инстанс-с-данными"></a>

# Move or copy an instance with data

<!-- arivo-languages -->
**English** · [Русский](migration.ru.md)
<!-- /arivo-languages -->

**Projects → Instance → Move or copy** offers two placement methods. Choose **With data** for a database, uploaded files or app settings inside a volume. Choose **Settings only** for data prepared separately.

For [linked external Compose](operations.md#link-external-compose), the link card cannot transfer data. The link belongs to the original Docker Engine and grants no filesystem access on another node. Prepare an independent migration plan covering actual volumes, host directories, the writable layer, addresses and who controls deployment. Verify the destination server separately after the move.

<a id="до-начала"></a>

## Before you start

For a template with an [explicit image tag](templates.md#image-tags), use 0.20 or newer on the panel, agents and executors of both servers. The destination must support the saved tag and exact images. An incompatible agent prevents the transfer before the source pauses. An installation without an explicit tag can still transfer to a compatible 0.19 server if the checks below pass.

- For data transfer, update the panel and both Arivo nodes to 0.18 or later. Agents must allow management. Transfers require no additional open port. Arivo checks agent versions during selection, before launch and throughout transfer. For older agents choose **Settings only** and prepare data separately.
- For **Settings only** on a background task without a web port, update the source agent to at least `0.18.0-rc.2`. Arivo checks process state before preparation and at confirmation. Running tasks require consent to parallel processing. If the state is unknown, reconcile or stop the instance first.
- To move a systemd service and then stop the source, update the destination agent and executor to a build that verifies the loaded startup command. Both background services and apps with published ports or domains require this check. With an external proxy you must also confirm the traffic switch.
- To move Docker or Compose and then stop the source, update the destination agent and executor to a build that checks every container’s ports. The initial `0.18.0-rc.2` check is incomplete. This includes background tasks with an additional public TCP or UDP port. Before stopping the source, Arivo verifies the release, images and publication, including absence of extra ports.
- To copy only settings to one server while keeping the original running, select **Create an independent copy and keep the original running**. Both tasks may consume one queue or write to an external database simultaneously. Verify this is safe before launching.
- If source shutdown after a settings transfer is unconfirmed, open **Check source instance**. Review its state and logs. Destination readiness and source shutdown have independent checks. The panel never repeats the stop command.
- Both nodes require matching CPU architecture, Docker, Docker Compose 2 or later and [restic](https://restic.readthedocs.io/en/stable/030_preparing_a_new_repo.html) 0.16 or later. No shared bucket, SFTP or permanent backup destination is required.
- After you select the second server, Arivo checks for restic on both nodes. If missing, select **Install restic** beside the corresponding name. Confirm the package plan. Arivo returns to the completed form. Package installation starts no transfer. For an installed version, open **Services → Components** to update.
- Create and verify a separate [backup](backups.md). The temporary transfer snapshot is removed when the session closes.
- Check external database connections, queue consumers, automatic restarts and webhooks. Choose a time when writes can pause. Stop external services writing to the same volumes yourself.
- During preparation and immediately before shutdown, Arivo checks containers using the volumes and the data directory of supported running databases. Another container on the same volume blocks transfer. Identify its owner and check again when the volume is free.
- Disable auto-deploy and jobs that could restart the source after the transfer. Keep containers, images and volumes unchanged from the console throughout the operation.

<a id="какие-данные-можно-перенести"></a>

### What can move

| Source | What transfers |
| --- | --- |
| Compose from Git, a server file, uploaded or pasted YAML | Saved description of the installed release, variables and local named Docker volumes owned by the instance. The destination gets a standalone Compose file. |
| Compatible Arivo template | The same verified template revision, settings, app secrets and named volumes. PostgreSQL, MariaDB and Redis ports stay local. |
| Systemd program, single Docker image, Compose without volumes, local build | Settings only. Prepare data and file access separately. |
| Template requiring an external domain, special network rights or devices, external database, host directories or external volume drivers | Use a separate data transfer method. If an isolated trial is impossible, the operation is blocked. |

Before shutdown, Arivo checks each service’s named volumes against image-declared storage locations and, for running containers, actual mounts. If a web service saves uploads to a named volume but PostgreSQL uses an anonymous one, verification stops before transfer. First migrate the database into a named volume using the appropriate database procedure and verify its contents. Changing the path alone may reveal an empty database. The backup excludes data in writable container layers.

The copy includes variable values and app files in volumes, including keys. Choose a trusted node. Credentials for Git, private registries, the server, panel and backup repository stay behind. Configure the required connections on the new server.

The transfer uses the same pinned image IDs as the original launch. Missing public images can be fetched by exact digest from Docker Hub, GHCR, Quay or registry.k8s.io. For local or private images, load the same build on the new server in advance. Before pausing writes, Arivo verifies IDs and platform.

<a id="выполнение"></a>

## Transfer steps

1. Select the server. If necessary, expand **Instance name and local port**. Keep the existing name or choose another within the same project. Arivo preserves any existing instance or retained volume.
2. Choose **Move with data** or **Create independent copy**. For a bot, queue consumer or app with a single active worker, use a move.
3. Select **Check transfer**. Compare servers, versions, volume size, available space and port. A sample packet over the agent channel gives a rough throughput estimate. The estimate excludes preparation, shutdown, restoration and startup.
4. Confirm the destination, data transfer and acceptable downtime. To copy a running instance, explicitly allow a second active copy. Without this consent, parallel launch is blocked. The plan lasts 10 minutes and is checked again on start.
5. Follow progress under **Projects → Placements**. Closing the tab leaves work running. After launch, open the new instance and verify app data. For a local port, use an SSH tunnel.
6. Assign domains and public bindings on the new server. Change DNS records, external webhook addresses, IP-bound keys and external proxy routes. Separately configure auto-deploy, schedules and backups. Arivo leaves external traffic switching to you.

<a id="как-проходит-проверка"></a>

### How verification works

When copying a running database to a server with older Arivo, check service name length. The complete dump filename exceeds the previous limit starting at 52 characters for PostgreSQL and 53 for MariaDB. If compatibility is unconfirmed, Arivo suggests updating the agent and executor before pausing writes. Updated servers support service names up to 64 characters.

To preserve registry image manifests, update the panel, agents and executors on both servers. Arivo compares the service, original Compose and pinned image ID. After copying, an older local tag at the destination is excluded from update suggestions. If the registry is unavailable, check the latest version after reconnecting. With older versions on both servers, manifest details may be lost.

For a move, Arivo stops the source app and captures volumes with no active writers. Production data and settings stay on the source. For a copy, the service stops during the consistent snapshot and resumes before transfer. For supported running PostgreSQL and MariaDB databases, copy mode also produces SQL dumps. Writes after the snapshot never synchronize to the copy. A source already stopped stays off.

Each job gets a separate encrypted restic repository with a one-time password. An mTLS channel transfers chunks through the panel. Operation logs and placement history omit the password, snapshot contents and variable values. After installation, the destination stores configuration under the same rules as ordinary deployment. Temporary executor directories contain plaintext before encryption and after extraction. Restrict access to these directories. Check for remaining temporary folders after a server crash.

The destination verifies stream size and checksum. Restic verifies contents during restoration. A trial instance runs on an internal Docker network without external addresses. Arivo checks services, port, configured HTTP route and test queries to supported databases. Before production launch it verifies new volume contents, paths, links, permissions and file owners. External ports, domains and redirects on the new server stay disabled.

Arivo 0.18 uses the same custom HTTP route check for trial and production launches. It expects 2xx. The panel follows no redirects, so a 302 to a sign-in page fails even the trial. Each check allows up to 12 attempts with a 2-second timeout and 650 ms pauses.

<a id="если-что-то-пошло-не-так"></a>

### If something goes wrong

- For a confirmed rejection **before production startup begins** on the new node, Arivo can remove volumes created for the move and resumes a previously running source. For a stale plan, the panel requests current status. Without a response it shows **Check current state**.
- From the first production startup attempt, destination volumes survive even a failed service check. A queue consumer may already have written new data. If the result is unknown in move mode, the source stays stopped. Reconcile after a disconnect or panel restart too.
- The source is never removed automatically. If you decide to remove it, check test data and the backup first. Removal is a separate action on the source server.

<a id="как-сверить-незавершённый-запуск"></a>

### Reconcile an incomplete launch

1. Pause external writes and automatic startup. Verify that the same worker is not active on both nodes at once. Check containers, received messages and recent writes on both servers.
2. On the destination, locate receipt `/var/lib/arivo-executor/instances/<key>/migration-pending.json`. Arivo writes it before creating the first production volume. With `phase=copying`, copying may have stopped mid-file. With `phase=launching`, the target may already have accepted writes. Without `phase`, assume a production launch was possible. Check instance, version, volume names, Docker labels `io.arivo.migration` and `active.json` if present. If only a successful response was lost, the receipt may already be gone.
3. Keep both data versions. Account for changes accepted by the new instance. Choose the production copy and verify its data before resuming writes. If uncertain, keep the source stopped and preserve the receipt.
4. After reconciliation, the destination administrator can move only `migration-pending.json` to a secure archive outside the Arivo directory. This lifts the block on panel reinstallation and removal. Volumes stay in place. Choose an unused name for any repeat transfer to prevent overwrites.

<a id="api-и-mcp"></a>

## API and MCP

Grant **Transfer between servers with data** (`migration`) for both entire servers. Scope restricted to one template or instance excludes transfers. Starting a delegated operation always requires owner approval under the bell. Ordinary placement access leaves transfer details private. See [connection and permissions](automation.md).

| Action under `/api/v1/control/panel/` | MCP tool | Permission |
| --- | --- | --- |
| `migration-review` | `panel_migration_review` | `read` |
| `migration-start` | `panel_migration_start` | `install` |
| `migration-status` | `panel_migration_status` | `read` |

Example check for source server `local` and destination node ID `edge-id`.

```json
{"source":"local","node":"edge-id","instance":"store:prod","as_instance":"new","mode":"move","bind":19080}
```

Pass `migration-start` the resulting plan’s `source`, `node` and `id`, a unique `request_id` and `confirm_data=true`. A running source requires `confirm_pause=true` plus mode-specific consent, `confirm_stop=true` for `move` or `confirm_parallel=true` for `copy`. Reusing the same ID never duplicates a transfer.

After owner approval, check `migration-status` with the original `source`, `node` and `id`. Job acceptance alone cannot confirm successful startup. Wait for `done`, `failed` or `unknown`. In the last case, reconcile both servers first. When `migration.source_running` is `null`, state is unconfirmed. After verification, `source_checked=true` confirms the observed result. The `target_key` field identifies the destination receipt directory.

A [settings-only transfer](servers.md#move-an-instance) has a separate check before source shutdown. For an external proxy the owner verifies addresses on the placement card. HTTP 200 alone is insufficient. Verify in the destination log that traffic reaches the new instance.
