<a id="копии-приложений-и-проверка-восстановления"></a>

# App backups and restore checks

<!-- arivo-languages -->
**English** · [Русский](backups.ru.md)
<!-- /arivo-languages -->

For another VPS, use [transfer with data](migration.md). This mode creates a separate temporary backup and preserves permanent storage settings.

<a id="подготовить-сервер"></a>

## Prepare the server

1. Select the app server. In **Maintenance → Backups**, choose **Install restic** if missing. Check the server, package list and dependencies. Confirm installation. When Arivo detects [restic](https://restic.readthedocs.io/en/stable/030_preparing_a_new_repo.html) at `/usr/bin/restic`, storage setup becomes available. Update an installed version in **Services → Components**.
2. Select the server in Arivo. Under **Maintenance → Backups**, choose **Connect storage**. Use a separate directory for each node.
3. Choose a long unique password. In a separate password manager, save the storage address, folder name, password and connection details. **If the server is lost, you cannot restore backups without the password.** For scheduled access, the executor stores parameters and the password in a file with mode `0600` under `/var/lib/arivo-executor/recovery`. The panel hides saved keys.
4. Set a limit of 1–90 backups per app installation. After writing a backup and after successful verification, Arivo [removes old snapshots](https://restic.readthedocs.io/en/stable/060_forget.html) for this installation only. Deleting and recreating an instance under the same name starts a new history. Older installations’ archives and backups without an installation ID stay listed. The new installation never automatically deletes them.

Allow extra space beyond the limit. If the last verified backup fails a repeat test, Arivo retains it until a newer one passes. When other backups still have valid verification, the most recent of those is protected too. Only currently verified backups count toward app update requirements.

If a backup shows **Old snapshot cleanup incomplete**, check storage access first. A successful write or data verification remains valid. The owner can choose **Retry cleanup of old snapshots**, check server, instance and limit, then confirm deletion. This neither restarts the app nor repeats backup or restoration. Even after old snapshots disappear, restic may still need to reclaim space. The warning clears after successful cleanup and rereading storage.

If one snapshot description is unreadable, remaining backups stay available. The owner sees the problem snapshot ID. You can create a backup or verify another one. Retention deletion and repository-wide space reclamation pause until full reconciliation, including cleanup retries after restart. Inspect the snapshot in restic and select **Refresh list**.

Arivo processes the restic list in chunks. Per repository, limits are 128 MiB per response, 200,000 snapshots and 120 seconds for listing. Reconciliation stops after more than 16 unreadable descriptions or 90 seconds of failed attempts. Disconnection, a limit breach or uncertain snapshot ownership stops backup before app shutdown. The previous index remains.

| Destination | Preparation |
| --- | --- |
| This server | Free space under `/var/backups/arivo/<folder>`. Backups on the same disk as the app cannot protect against disk loss. |
| S3 | HTTPS address, existing bucket, region if needed and keys for reading, writing, listing and deleting under `arivo/<folder>`. Use a dedicated prefix without unrelated data. |
| Another server via SFTP | Domain, port 22 and a dedicated user with write access to `arivo/<folder>` relative to their home directory. Arivo can manage the second server. Connecting an agent alone provides no SFTP access. |

For SFTP, set up a dedicated key at `/etc/arivo/backup_ed25519` with mode `0600` on the source node. Add only its public part to the recipient’s authorized keys. Verify the host key over a trusted channel and put the OpenSSH known_hosts entry in `/etc/arivo/backup_known_hosts`. A mismatch prevents the executor from connecting. Interactive passwords are unsupported.

Changing destination leaves existing data in its original folder. To reconnect, clear **Create new empty storage**, enter the previous settings and password, then refresh. Arivo can rebuild the list from encrypted backups. If local verification records are lost, test restoration again.

Each settings save creates a new destination ID. Even with the same address, credentials or retention rules may have changed. Check server, path and app status before a new backup. After changing storage, reopen and save the schedule again.

<a id="данные-связанного-внешнего-проекта"></a>

### Linked external project data

[Linking external Compose](operations.md#link-external-compose) provides no proof of a backup and adds no schedule. Before replacing an image, check what data lives in named volumes, host directories and the writable container layer. Save changes from that layer separately. Record actual volume names, paths, database version and test restore result. Switching images cannot recover data after a migration.

<a id="создать-копию"></a>

## Create a backup

On a Compose or template app card, choose **Create backup**. Verify server, storage, release and downtime warning. Keep data restore testing enabled. Choose a time when downtime is acceptable. If storage, release or running state changes before confirmation, the panel shows the new conditions. Backup waits for renewed confirmation.

You can close the dialog after backup starts. For the selected verification to start, leave the tab open on the same server. Switching servers or signing out prevents a pending verification from starting. Open the original server, find the saved backup by time and choose **Restore for testing**. If the server reported a verification error for an existing snapshot, select **Check again**. This avoids stopping the app and taking another backup.

If restic returned a snapshot ID but Arivo could not save it in the local index, keep the ID. Select **Reconcile and verify snapshot** or open **View backups → Refresh list**. The first option locates that exact snapshot in the confirmed repository and starts a test restore without creating another backup.

If the refreshed list lacks the ID or storage settings changed, backup creation stays disabled in this tab. Verify storage first. After manual review, select **Allow a new backup** to lift only the form restriction. A fresh backup still requires separate confirmation.

**If the server did not confirm the result**, open **View backups → Refresh list**. Check the latest snapshot time, verification result, test instances and app state. The operation may have finished during the outage. Another backup may stop the app again. If storage has changed, also check the previous location. Refreshing the current repository shows only its snapshots.

- The executor first checks conditions under a server-wide lock. It verifies mounted volumes and image-defined storage locations for each service. If the app writes uploads to a named volume but PostgreSQL uses an anonymous volume, backup stops before shutdown. Connect the database to a named volume containing its data and verify the contents. Simply replacing the path could expose an empty database. Third-party drivers and redirected paths are rejected.
- For official Docker Hub PostgreSQL and MariaDB images and the Immich template’s PostgreSQL, the executor asks the running database for its actual data directory before stopping services. If the query fails or the path lies outside named volumes, backup cannot start. A nested path is valid. For example, a volume mounted at `/var/lib/postgresql/data` includes `PGDATA=/var/lib/postgresql/data/cluster`. The adjacent directory `/var/lib/postgresql/data-other` lies outside it.
- Before shutdown, Arivo checks who uses the volume. If another container mounts it, backup stops. Review that container’s purpose on the server. Arivo leaves unrelated containers running. If Docker still lists the app container after shutdown, backup requires confirmed process exit and another check that the volume is free.
- The executor stops app services, dumps running PostgreSQL and MariaDB databases from supported images, then stops the databases. Volumes are copied with no active writers. A stopped instance stays off. For it, Arivo checks image storage locations and the explicit Compose `PGDATA` path. Confirm the actual path from variables and launch parameters during a test restore. A stopped database produces no SQL dump.
- Before stopping containers, Arivo temporarily removes their routes from the managed proxy. Before sending the backup to storage, the executor resumes operation, checks containers, addresses and availability, then restores routes. If restart is unconfirmed, routes remain disabled. Open **Projects** and reconcile the instance. Check external proxy settings separately if you entered container IPs manually.
- Arivo makes separate snapshots of detected SQLite copies using the SQLite Backup API.
- The executor’s temporary directory contains unencrypted data. Reserve space for volumes and dumps. Restic encrypts data before transfer. After an abnormal process exit, check app status and temporary directories.

A backup includes the original description, instance settings with secrets, volumes, dumps and image IDs. It excludes the images themselves, external databases, arbitrary server folders and Git and registry connection keys. On another machine you need the original Docker images with identical IDs. Keep custom builds in an accessible registry.

For recurring backups, select **Schedule** beside the instance. The task appears under **Maintenance → Jobs**, with upcoming dates, pause, manual start and history.

The schedule is tied to the app installation, repository and approved operating mode. Release updates and rollback preserve the job. Before each run the panel retrieves the current release and sends it for revalidation. Changed storage or running state blocks backup.

Removing an instance pauses associated jobs. After losing an agent response, the panel rechecks the installation before starting. Another app with the same name cannot inherit consent to downtime. Jobs saved before 0.18.0-rc.2 also require review. On a card marked **Verification required**, select **Edit**, check the installation, path and downtime, then save. For a paused task, select **Resume** separately.

- Set a **Start window** of 1–60 minutes. The default is 5 minutes. With a 03:00 schedule, backup can start before 03:05. The deadline leaves work already in progress uninterrupted. Remote servers require agent support for window checks. If warned, update the agent first.
- Backups run sequentially on each server. After an outage, the panel accounts for skipped runs and checks only the most recent due time. For example, if yesterday’s run was missed and the panel returns at 03:01 today, a 03:00 backup with a five-minute window can still start. At 03:05 the window is closed. An overdue backup never stops the app. **Run now** displays the server, instance, destination and downtime conditions. Its window starts at confirmation.
- After a lost response, verify the latest snapshot on the instance card before retrying. The panel retries saving results after a temporary database error. Repeat backup creation only for a confirmed rejection before work began.

Failures and skips appear under the owner’s bell. For external delivery, enable notifications in the schedule and choose urgent message recipients in **Integrations → Alerts**.

<a id="сопоставить-копию-и-проверку"></a>

## Match a backup with its verification

The owner sees **Data protection** on Compose instance cards and in update plans. The first date indicates creation of the latest backup. The second shows the most recent confirmed data restore. Compare snapshot IDs, creation date of the verified backup, its release and contents. After a new backup, prior verification remains tied to its original snapshot.

Expand **What was checked**. Reading an archive and starting services without checking contents cannot prove that data returned. An incomplete index displays available records with a warning. If restic or the local archive is missing, the panel shows the previous index without recreating directories on view. A remote storage card shows last known state. Select **Refresh list** to reconcile with storage before replacing data.

**Check latest backup** opens an isolated check of the selected ID. **Restore to production** displays a separate transfer procedure that requires stopping writes. Opening instructions leaves production database files intact. Make an independent backup of the current state and check schema and version compatibility.

<a id="проверить-или-восстановить"></a>

## Verify or restore

A backup of a template with an [explicit image tag](templates.md#image-tags) keeps that selection and its exact images. Use 0.20 or newer to read it, even if the original instance has been removed. Before rolling back Arivo, make sure you can still run a compatible reader. For a catalog installation without a saved tag, Arivo keeps the older archive format and verifies the image IDs before creating the copy.

Under **Backups**, select the project and instance. The list includes removed apps with retained snapshots. A page displays up to six snapshots. Choose **Older backups** for older dates. Members with read permission see their authorized projects and verification results.

Before resuming regular backups, update the panel, agent and executor on the app server. The initial 0.18.0-rc.2 build lacks protection against local index loss. Until agent upgrade, a new panel allows viewing previous backups and blocks operations involving rotation. After updating, check the next scheduled run.

Select **Refresh list** after upgrading. On the first transition from an older index, Arivo compares each snapshot’s metadata with a small manifest file in restic. The app keeps running. For subsequent checks, a checksum in the local index binds the snapshot ID, manifest and restore confirmation. Verification avoids redownloading all volume data.

An older index may have been reconstructed from the repository without previous verification markers. Such records look like snapshots never checked. Arivo protects both categories. Recheck if IDs or contents differ or a prior marker is ambiguous. For an incomplete history warning, verify a recent backup from each affected installation before resuming automatic cleanup.

For a missing or damaged index, choose **Refresh list**. Arivo rereads snapshots from the repository without deleting archives, retaining only local markers it can match to snapshot data. The executor also compares the snapshot list to storage before stopping the app.

If some verification history is lost, Arivo pauses cleanup for that installation. Reserve space for additional backups. Verify restoration of a newer backup from the same installation. If two snapshots share the same timestamp to the second, prefer a newer snapshot with a later time. Other installations retain their limits.

Owners can select **Restore for testing** beside the desired date. Arivo first [checks archive files](https://restic.readthedocs.io/en/stable/050_restore.html), copies them into new volumes and verifies contents and permissions. It then starts Docker Compose on an internal network without publishing ports or domains. Successful startup and data verification are separate results.

For PostgreSQL, the panel compares the data directory and running cluster identifier with `global/pg_control` in the backup. For MariaDB, it checks the system database path and file presence in the source snapshot. This cannot guarantee every app record is correct. A supplementary SQL dump alone cannot replace a volume during test restoration. Configured HTTP checks require a 2xx response without a redirect.

Names `postgres`, `library/postgres`, `docker.io/postgres` and `docker.io/library/postgres` refer to the same official image. The same check applies to MariaDB and names prefixed with `index.docker.io`. Third-party images, including ones from a private registry, need separate database verification. Arivo checks named volume contents without inferring the database type solely from the last component of the image name.

Verification markers from versions before 0.18 require another data check. The snapshots remain intact. Until data verification succeeds, those backups cannot authorize updates requiring a verified recovery point.

New verification records bind to a release, images, Compose description and instance settings. Changing only a container’s internal IP or restart time preserves the result. If an earlier 0.18.0-rc.1 verification no longer applies after an address change, test restoration of that archive again. The backup must still be no more than 24 hours old. Changes to ports, images, volumes or app settings require a current backup.

By default the test copy is deleted after verification. For manual inspection, enable **Keep test instance**. Its card shows the temporary project name. Remove it there after inspection. Each server can retain up to five test projects. Removing one preserves the original snapshot and production instance.

Before creating temporary resources, the executor writes a receipt to `/var/lib/arivo-executor/recovery/arivo-check-…/trial.json`. After interrupted verification or removal, **Retry cleanup** remains available under **Test instances**. Check Docker availability, wait for active verification to finish and retry cleanup. The executor verifies ownership of containers, networks, volumes and tags, skipping resources already removed. If labels or images differ, compare them manually to the receipt first. Older test instances may lack image confirmation after container removal.

The `arivo uninstall --dry-run` command lists blocking projects. Uninstallation stays blocked until normal cleanup removes test instances, even with `--keep-apps`. Extracted data may contain passwords. Never delete the receipt manually.

<a id="проверка-сетевых-шаблонов"></a>

### Network template checks

For Headscale, AdGuard Home and Outline, **Keep test instance** is hidden. The selected snapshot determines the mode even if the original instance is gone or another app has taken its name. If the server cannot confirm the mode, only temporary verification is available. Refusal to retain a test instance preserves earlier successful verification.

Arivo checks all network template images and starts only the process needing the data, on an isolated network. This test has no public bindings, user commands or container logs. Temporary volumes are deleted afterward.

- **Headscale** opens the restored SQLite database and node key with a local test relay map. Arivo checks the `/health` response.
- **AdGuard Home** uses saved configuration and data. Arivo checks that the admin API requires authentication and verifies the CoreDNS image. It starts no additional DNS listener.
- **Outline** checks the original certificate, key and settings. The temporary process gets its own certificate and token. Arivo checks the HTTPS API response without sending client keys to the panel.

If original release information is missing, Arivo can verify images against immutable digests from a trusted template while the corresponding images remain on the server. A mutable tag alone is insufficient without release details. In this case, the snapshot stays in storage without a new verification marker. Restore the original images and release details or test recovery in a separate lab.

<a id="остальные-ограничения"></a>

### Other limits

Apps with additional system privileges or external resources may need a separate test environment. Successful backup creation alone cannot confirm recovery. This form never overwrites a running instance. For individual files or a dump, use restic and an empty restricted directory outside the running instance. Verify contents before transfer.

The emergency panel backup created during an Arivo update is separate. Uninstalling Arivo can affect local access settings. Check external backups and the password before removal.

<a id="api-и-mcp"></a>

## API and MCP

| Node operation | Area and permission | Purpose |
| --- | --- | --- |
| `backup-status` | backups · read | Optional `id` as `project:instance`, `limit` from 1 to 100, `offset` and `instances_offset` from zero |
| `backup-save` | backup-storage · change | `settings`, `stored` and `initialize`. Delegated operations require owner approval. |
| `backup-refresh` | backup-storage · change | Reread repository status without deleting snapshots |
| `backup-create` | backups · change | From the target object in `projects`, read `id`, `runtime.release`, `runtime.lineage` and `runtime.running`. Pass them as `id`, `release`, `lineage` and `running`. Include `destination` from `backup-status` and `confirm=true`. Setting `running=true` confirms acceptance of a temporary interruption of writes. |
| `backup-verify` | backups · change | `id`, full `snapshot`, `confirm=true` and optional `keep` and `destination` to verify the same repository |
| `backup-discard` | backups · delete | `id`, `key` from the test project and `confirm` |

In `backup-status`, `items` contains a page of snapshots and `total` is the filtered total. Continue with `offset` set to `next_offset` until it returns `null`. The independent `instances` list includes accessible archives, snapshot counts and dates of the last backup and successful verification. For additional pages pass `next_instances_offset` in `instances_offset`. The `protected` flag indicates protection beyond the limit. With `instances[].history_uncertain=true`, an installation has lost local verification markers and cleanup is paused. For `incomplete=true` update the agent, as an older list may be truncated.

If `backup-create` returns `index_pending=true`, the archive is already written. Pass its `snapshot`, the same `id` and previous `destination` to a confirmed `backup-verify`. For a damaged local index, call `backup-refresh` first. To locate one snapshot, pass `backup-status` its `id` and full `snapshot` ID, then verify `destination`. Avoid repeating snapshot creation.

When the owner requests `id` and a full `snapshot`, the executor checks the selected instance description in the archive. `items[].keep_allowed=true` permits retention of a test instance. Without this flag, use `keep=false`. General listing never reads the archive. On `unreadable_snapshot`, check the named snapshot and reconcile storage again. `partial_index=true` means one snapshot was located. For a complete check and resumption of cleanup, call `backup-refresh`.

Delegated `backup-refresh` and `backup-save` return operation confirmation. Request `backup-status` separately with backup read permission for the list.

The destination version `destination` contains no password. On `index_error=true`, request `backup-refresh`. The response’s `items[].verification` records timestamps for archive checks (`archive`), service startup (`services`) and data confirmation (`data`). Incomplete steps have zero time or no entry. Only verified data yields a nonzero `checked`. The `recheck=true` flag calls for a repeat check.

Check for `backup_protocol=2` in `backup-status`. The `items[].lineage` field identifies the installation. An empty value indicates a legacy archive. If `retention_pending=true` appears in a snapshot or verification result, tell the owner about incomplete cleanup. Only the owner can retry cleanup in the panel. API keys and MCP cannot perform this action.

Changes require a UUID `request_id`. Send `panel.job-save` the fields `job.action=backup`, a single server in `job.targets`, the full ID in `job.instance`, scheduling details and `job.backup` containing `destination`, `running`, `lineage` and `release` from fresh responses. Optional `job.window_minutes` sets the start window in minutes. `job.verify` enables automatic verification. Delegated schedule management requires the corresponding backup permissions and owner confirmation.
