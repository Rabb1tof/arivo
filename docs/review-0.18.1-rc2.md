<a id="переход-на-arivo-0181-rc2"></a>

# Upgrade to Arivo 0.18.1-rc.2

<!-- arivo-languages -->
**English** · [Русский](review-0.18.1-rc2.ru.md)
<!-- /arivo-languages -->

This prerelease for test installations includes the [0.18.1-rc.1 changes](review-0.18.1.md). The stable channel stays unchanged.

> [!IMPORTANT]
> Before upgrading, make an independent backup of the panel configuration and database. Verify server console access. The local permission format changed. After a successful upgrade, built-in manual rollback of the panel or agents to 0.18.1-rc.1 is unavailable.

<a id="порядок-обновления"></a>

## Update sequence

1. Under **About → Updates · Panel and agents**, choose **Prereleases**. Verify `0.18.1-rc.2`. Confirm the panel upgrade first, then the agents. For a first installation or versions without channel selection, use [this release’s installer](https://github.com/Rabb1tof/arivo/releases/tag/v0.18.1-rc.2). Retain the current role and launch mode on each server.
2. Check sign-in and agent connections. Some package, backup and app transfer operations require updated agents and local executors. Check each node’s permissions with `sudo arivo settings --show`.
3. After a lost response, wait for reconciliation of that same attempt. If rollback after reinstall was interrupted, check `sudo arivo update status` and the [recovery procedure](release-channels.md#interrupted-rollback-during-reinstall). Preserve the emergency bundle. Leave the lock in place and keep the running service’s database intact.

<a id="что-проверить"></a>

## What to verify

- **System packages.** Review maintenance windows and dpkg state. The new `dpkg-recovery` permission stays disabled on upgrade. Combined with `packages`, it allows the owner to review and separately approve configuration of all unpacked packages, including those installed outside Arivo. Explicitly selecting `manual` or `all` again enables both rights. [Node permissions](server-permissions.md) · [Finish configuration](system-updates.md#finish-dpkg-configuration).
- **Backups.** For an unreadable snapshot warning, inspect the snapshot with restic and refresh the list. Storage cleanup pauses pending full reconciliation. Test restoration of a healthy backup. Delegated `backup-refresh` and `backup-save` return confirmation. To list backups, request `backup-status` with backup read permission. [Guide](backups.md).
- **Logs and notifications.** Check recent proxied requests and notification recipients. If Arivo reports an old Traefik log format, plan to disable and reenable collection. The proxy may restart briefly. [Maintenance](maintenance.md) · [Notifications](operations.md).

[Change history](../CHANGELOG.md) · [Tests](../tests/README.md) · [Stable channel restriction](https://github.com/Rabb1tof/arivo/issues/116)
