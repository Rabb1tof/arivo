# Upgrade to Arivo 0.19.0-rc.1

<!-- arivo-languages -->
**English** · [Русский](review-0.19-rc1.ru.md)
<!-- /arivo-languages -->

This prerelease for test servers builds on [0.18.1-rc.2](review-0.18.1-rc2.md). The stable channel stays unchanged.

> [!IMPORTANT]
> Back up the panel configuration and database independently. Check recovery console access and [rollback limits](#manual-rollback).

## Update in order

1. Record each server’s version, role and launch mode. Check permissions with `sudo arivo settings --show`.
2. After publication, select **About → Updates · Panel and agents → Prereleases**. Verify `0.19.0-rc.1` before confirming. For a first installation or a build without channel selection, use [this tag’s installer](https://github.com/Rabb1tof/arivo/releases/tag/v0.19.0-rc.1). Preserve the existing role and launch mode.
3. Update the panel first, then agents and executors. Verify sign-in, versions, connections and permissions. After a lost response, check the same attempt with `sudo arivo update status` before retrying. [Recover after an interrupted reinstall](release-channels.md#interrupted-rollback-during-reinstall).

## Check access and languages

- Upgrades and reinstalls retain [local permissions](server-permissions.md). New agents default to `observe`. New panels default to `basic` for app deployment, app logs, manual backups, Git, registries and monitoring. App deletion, public access and system logs require additional permissions.
- The panel defaults to English. Choose English, Russian or German separately for [your account and each notification destination](languages.md). Previews send nothing. Queued retries keep their original language.
- Repeat any [server profile comparison](workflows.md#apply-a-profile-after-connecting-a-server) prepared before the upgrade.

## Check apps and monitoring

- Find a [container](services-storage.md#find-a-container-and-open-its-log) by port or ID. Check process state, health, replicas, bindings and mounts. For an HTTP 502, compare [logs](services-storage.md#compare-logs) and events at the request time.
- Check [CPU peaks and gaps in service history](diagnostics.md#compare-a-peak-with-service-history). [Preview startup after reboot](operations.md#what-will-come-back-online).
- Verify private Git access on the destination server. Review [launch changes](deploy.md#compare-launch-settings) again if the revision changes. Compare the latest [backup](backups.md) with the last verified restore. Check [DNS](domains.md), TLS and HTTP separately.

## Link a running Compose project

The owner needs `compose-link` on the selected server. For a remote server, the agent must allow management. In [Services → Containers → Group by project](operations.md#link-external-compose), choose **Manage in Arivo**. Check [YAML and environment files](deploy.md#external-compose-source) in launch order. Compare replicas, ports and volumes with Docker. Keep observing if they differ or the agent lacks support.

**Link without restarting** records the association without redeploying. After a lost reply, check **Projects** on the same server. You can review and cancel the first change plan. Deployment stays with the original operator. **Unlink without stopping** removes the association and draft. Containers, files and data stay in place.

## Verify SSH access

- To change the [port](ssh.md#change-the-ssh-port) or [sign-in method](ssh.md#choose-sign-in-methods), the owner needs HTTPS and `ssh-admin`. Keep the original session open. Check server and provider firewalls. Keep the old port allowed. Open a new connection as the selected administrator using the required method. Verify the sign-in and save within three minutes. Without confirmation, the server rolls back automatically. Check access again.
- [SSH TOTP](ssh.md#second-factor) also requires `ssh-mfa`. The protected user signs in with a key, Linux password and code. A separate sudo administrator signs in independently. Verify both new connections before confirming.
- With `ssh-protection`, compare the listener and Fail2ban action ports. A mismatch blocks new bans. Configure [SSH notifications](ssh.md#protection-and-notifications) under the bell per server. External delivery can include usernames.

## Manual rollback

Run `sudo arivo update status` on the server. If the previous build is compatible, `sudo arivo rollback` verifies the saved files and replaces only the executable. The current database, permissions, jobs and agent registration remain intact. Verify the running version, sign-in and permissions afterward.

The local policy still uses `schema=4`. For example, a saved 0.18.1-rc.2 build with a verified data format can read a policy containing only `connections`. It cannot read `compose-link`, `app-deploy`, `app-logs`, `app-backups` or `monitoring`. If any of those names are present, Arivo refuses rollback before stopping the service. Arivo also checks the active SSH policy. A custom port alone is compatible. The previous reader rejects the new `publickey` and `key_only` fields, even after key sign-in has been re-enabled. Keep the installation intact and [check the reason](release-channels.md#upgrade-to-0190-rc1).

[What’s new](../CHANGELOG.md) · [Installation](installation.md) · [All guides](README.md)
