<a id="переход-на-arivo-0181-rc1"></a>

# Upgrade to Arivo 0.18.1-rc.1

<!-- arivo-languages -->
**English** · [Русский](review-0.18.1.ru.md)
<!-- /arivo-languages -->

This prerelease targets test installations and includes the [0.18.0-rc.2 changes](review-0.18-rc2.md). Publishing it leaves the stable channel untouched.

> [!IMPORTANT]
> Before upgrading, make an independent backup of the panel configuration and database. Verify server console access. The backup index format changed. Successful migration blocks manual rollback to 0.18.0-rc.2. Emergency recovery after startup failure works independently.

<a id="порядок-обновления"></a>

## Update sequence

1. Open **About → Updates · Panel and agents** and choose **Prereleases**. Verify `0.18.1-rc.1` and approve the panel update first, then the agents. For a first installation or versions without channel selection, use [this release’s installer](https://github.com/Rabb1tof/arivo/releases/tag/v0.18.1-rc.1). Retain the existing role and launch mode on active servers.
2. Confirm that every agent connected. Applying packages, managing backups and some transfers require updated agents and executors. Check permissions with `sudo arivo settings --show` on every node.
3. After a lost upgrade response, wait for reconciliation of that attempt. For an interrupted switch, check `sudo arivo update status` and [recovery state](release-channels.md). Establish the outcome before requesting installation again.

<a id="что-проверить-после-перехода"></a>

## What to check after upgrading

- **Backups.** For an incomplete index warning, refresh the list and test restoration of a recent backup. Old snapshots may use additional space until reconciliation. If you have the snapshot ID, repeat its verification. For jobs created before 0.18.0-rc.2, [verify the installation binding](backups.md).
- **Packages.** If the previous APT update stopped, open **Maintenance → Updates → System packages** and choose **Check state**. The owner can open **Finish configuration**, review packages and services and confirm separately. Choose a time when services can restart. [Finish dpkg configuration](system-updates.md).
- **Request log.** On an older Traefik format warning, plan to disable and reenable collection. The proxy may restart briefly. Panel installation alone keeps the existing proxy version.
- **Connectivity and SSH.** For a direct connection, verify access to the panel’s specified TCP port from the agent address. For a tunnel, check port forwarding. UFW rules stay unchanged. [Connect agents](servers.md) · [SSH sign-in history and alerts](ssh.md).

[Change history](../CHANGELOG.md) · [Tests](../tests/README.md) · [Stable channel restriction](https://github.com/Rabb1tof/arivo/issues/116)
