<a id="пакеты-ос-и-обновление-приложений-по-очереди"></a>

# OS packages and rolling app updates

<!-- arivo-languages -->
**English** · [Русский](system-updates.ru.md)
<!-- /arivo-languages -->

Select a server in the header. To install or update packages, update the panel and agent and allow agent management. Older agent builds may show a plan but safe application requires the new protocol. Each server’s administrator still controls the local `packages` permission. In Docker mode, the panel sends commands to the executor on the host. System package changes affect the server OS.

<a id="установить-компонент"></a>

## Install a component

1. Open **Services → Components → Install**.
2. Search by purpose or name. If a component such as Docker Compose is missing from the list, refresh configured repository metadata and check package availability for your system.
3. Select **Check**. Verify the source and version, additional packages, available space and services.
4. Confirm installation. Arivo recalculates the transaction and stops if versions or dependencies changed. It skips reinstallation of packages already present.

Only components on the [executor’s list](../src/packages.rs) found in configured sources are available. The form cannot add repositories or substitute packages. If installation requires upgrading an existing dependency, approve it through system updates first.

<a id="компоненты-при-развёртывании"></a>

## Deployment components

The wizard and instance card check selected servers. Repositories need Git. SSH URLs also need the OpenSSH client (`openssh-client` on APT or `openssh-clients` on DNF). Containers require Docker Engine and, for Compose, the Compose plugin version 2 or later. Git over HTTPS works without an SSH client. If Docker is installed but unresponsive, check the service under **Services**.

Select **Check installation** beside the component, choose a package and verify the plan for the specified server. Installed packages offer an update check. If trusted sources lack the version you need, refresh the list and check again. Arivo leaves repositories, network rules and SSH sign-in settings unchanged. System package installation can restart related services.

The wizard keeps a draft in the open form. Component checks send only the launch method and indicators for Git and SSH. Package manager requests contain no project URL, variables or secrets. Navigating away or reloading the tab discards the unsaved draft.

If you entered an HTTPS URL and then choose to create an SSH key, Arivo rechecks Git and the OpenSSH client before generation. If required, select **Check installation**, inspect changes and confirm. Return to the completed form and select **Create SSH key**. Installing the client leaves the SSH server disabled if it was off.

For SMART, open **Maintenance → Disks and cleanup → Advanced settings → Drives and SMART**. If the utility is missing, choose **Install smartmontools**. Review the plan before applying changes. If the local package list lacks the package, refresh it in the same dialog. The panel rechecks SMART after installation. A hypervisor may hide disk data even when the tool works.

<a id="обновить-ос"></a>

## Update the OS

Before selecting packages, choose **Refresh list from repositories** and confirm the download. The panel shows progress and the result, including an empty fresh list. Other package operations on this server remain unavailable during the check. You can leave the page and return to check status. If a source fails to respond, check its availability and retry the download. **Check state** rereads system state without downloading a new index.

Under **Maintenance → Updates → System packages**, select individual rows or **Security fixes**. Choose up to 256 packages at a time. The security filter uses repository information and vendor advisories. Lack of a label offers no guarantee of safety. Held versions are excluded.

- Review changes and dependencies. Arivo lists known related services. Package scripts and library updates may affect additional processes.
- Choose to start upon confirmation or **In the maintenance window**. Specify local browser time and a duration from 30 minutes to four hours within the next week. The window limits when the update can start. It never interrupts a running transaction.
- Recheck the server and select **Update** or **Schedule**. You can cancel a pending job. If the package manager is busy, wait until it is free and recheck the plan. Arivo leaves system locks in place.
- After completion, review verified package versions, the running kernel and any remaining actions separately. Arivo’s update list and package manager information refresh independently. Refresh the overall summary after installation.

Arivo saves the maintenance window and log entry together. A failed scheduling request creates no new window. A failed cancellation keeps the existing window in effect. After a disconnect, verify state on the selected server before another action.

If an APT proposal disappears after approval, check versions and sources again. For a repeated request after successful installation, Arivo compares the saved plan, all its package versions and dpkg state. A match prevents reinstallation.

Updates involving removal, forcibly releasing holds, downgrading or changing distributions require a separate process. Packages have no universal rollback. Verify provider console access and suitable backups before upgrading.

<a id="завершить-настройку-dpkg"></a>

### Finish dpkg configuration

If APT stopped during installation, open **Maintenance → Updates → System packages** on this server and choose **Check state**. Wait for the package manager to become available. After a lost response, check state first. Rebooting alone cannot finish configuration.

| Status | Meaning |
| --- | --- |
| Installed | dpkg confirmed configuration and the version from the latest plan |
| Configuration required | The package was unpacked or configuration was interrupted |
| Processing pending | Deferred package actions, called triggers in dpkg, remain |
| Not updated | The expected version is missing. Recheck remaining updates after finishing configuration |

Incomplete changes remain visible after upgrading Arivo even if the original plan is missing. A damaged database, unknown trigger, held package or broken dependencies require an administrator to inspect the package manager manually.

Calculating and applying the plan require [local permissions](server-permissions.md) `packages` and `dpkg-recovery`. The latter defaults to off when upgrading older nodes. The local administrator can enable both with `sudo arivo settings --enable packages,dpkg-recovery` if needed.

The plan shows whether each package’s name, architecture and version match the last Arivo installation or update plan on this server. Matching details cannot establish file provenance. On confirmation, dpkg processes the **entire** displayed list, including packages outside the Arivo plan.

1. In an owner session, choose **Finish configuration…**. Cancel any scheduled update first.
2. Verify the server, unpacked versions, pending triggers and related services. Configuration runs system scripts from local packages. They can restart other services too. Confirm only known changes. dpkg neither downloads packages nor rechecks the origin of unpacked files.
3. Acknowledge the review and select **Finish configuration**. If the list changes or new triggers appear, recalculate. Check the result and remaining updates. Older installed packages need a new approved plan to upgrade.

Only the owner can perform this step in the panel. Schedules, API keys and MCP cannot trigger it.

<a id="перезагрузка"></a>

### Reboot

A package plan never requests a reboot automatically. In **System packages**, choose **Reboot server**, enter the displayed name and acknowledge downtime. The request belongs to the current boot. A deferred systemd job runs it after 15 seconds. All services may become unavailable, including the panel itself.

When connectivity returns, reopen system packages. A changed boot ID confirms that the system restarted. Compare the kernel before and after. If the agent fails to return, check network and OS state through the provider console.

Once the executor confirms a reboot, a warning about log failure cannot cancel it. After a lost response in the reboot form, the panel rereads boot status. For approval through notifications, check the receipt and state on the selected server. Verify before issuing another command.

<a id="требования-к-пакетному-менеджеру"></a>

### Package manager requirements

The executor uses the system Python 3 and its standard distribution module. Install any missing module through the node’s trusted package manager. The table lists tested combinations.

| OS | Module | How the transaction is determined |
| --- | --- | --- |
| Debian and Ubuntu | `python3-apt` | [APT Cache](https://apt-team.pages.debian.net/python-apt/library/apt.cache.html), repository and dpkg state checks |
| Rocky Linux with DNF 4 | `python3-dnf` | [DNF Base](https://dnf.readthedocs.io/en/latest/api_base.html), dependency resolution without removals, RPM signature verification |
| Fedora with DNF 5 | `python3-libdnf5` | [libdnf5 transaction](https://dnf5.readthedocs.io/en/stable/tutorial/bindings/python3/transaction.html) and signature checks before application |

The executor checks current records against the agreed versions, sources, checksums and dependencies. If a signature is unavailable, inspect repository keys yourself. This interface excludes password recovery, arbitrary commands and installation from an external URL.

Approved APT changes run in a separate temporary [systemd](https://manpages.ubuntu.com/manpages/noble/man1/systemd-run.1.html) service. It rechecks permission and plan, and can set SUID/SGID bits needed by packages such as `sudo`. The main executor retains [RestrictSUIDSGID](https://manpages.ubuntu.com/manpages/noble/man5/systemd.exec.5.html#RestrictSUIDSGID=). If Arivo cannot start this service or verify the required rights, it stops before unpacking. Leave executor service settings unchanged.

<a id="обновить-группу"></a>

## Update a group

1. Open **Maintenance → Updates → Choose apps**. Add instances in the desired order. Start with a test server. Reorder with **Move up** and **Move down**.
2. Choose a window. Select **Check updates and backups**. Add up to 16 targets. Managed volumes require a [verified backup](backups.md). A major template version change, new settings, service membership changes or volume moves require a [separate review](catalog.md).
3. Check compatibility. For Git and custom images, Arivo cannot determine what app changes mean. Verify that the approved commit or image requires no separate data migration.
4. Confirm. Each instance follows its normal update and launch checks. Only success starts the next step. You can close the page.

On error, open the queue and address the cause. **Resume** starts a one-hour window from the first incomplete step. If installation succeeded and verification failed, only the launch check repeats. If versions or backups changed, end the queue and prepare a new one. Stopping leaves completed updates in place.

<a id="доступ-из-api-и-mcp"></a>

## API and MCP access

Select areas in key settings. Mark allowed components for installation. An empty list blocks first installation. App deployment permission grants no authority to change the OS. Rolling updates have their own area. This requires access to entire servers in the group without a template filter. Actions with deferred effects require owner approval under the bell.

| Area | Operations |
| --- | --- |
| `components` | `node.package-requirements` accepts `method` (`systemd`, `docker`, `compose`), `git` and `ssh`. `node.package-list` returns installation and update proposals |
| `package-install` | `node.package-install-plan` accepts `component`. To apply, send `node.package-install` the same component and fields `plan`, `transaction`, `start` and `end` from the plan |
| `os-updates` | `node.package-refresh`, `node.package-upgrade-plan`, `node.package-upgrade`, `node.package-cancel`. Use `packages` with exact `id` values, for example `curl:amd64` |
| `servers` and `reboot` | `node.system-boot` returns `boot` and `hostname`. `node.server-reboot` requires `boot`, the entered name in `confirmation` and explicit confirmation |
| `app-updates` | `panel.app-update-options`, `panel.app-update-plan`, `panel.app-update-start`, `panel.app-update-status`, `panel.app-update-stop`, `panel.app-update-resume` |

In a `server-reboot` receipt, `pending` in `result.state` means the executor accepted the reboot request. A top-level `pending` status means the request awaits the owner’s decision. After confirmed actions, `audit_failed` and `status_failed` indicate errors saving the journal or local status. Verify the result with `system-boot` or `package-list`.

Before stopping, reread `plan` from `app-update-status`. Pass `id`, `generation`, `confirm: true` and explicit `intent: "pause"` or `intent: "cancel"`. A stale pause request cannot terminate the queue. Resuming also requires the latest generation.

The update center records app check time separately from the system package timestamp. Checking packages alone leaves the validity of earlier app proposals unchanged. Image notifications have separate preferences for current tag changes, new compatible tags and major versions. For `version-reminder`, specify `node`, `key`, `version`, `offer` (`direct`, `tag` or `major`) and action `day`, `skip` or `resume`.

Specify the window in Unix seconds. To apply, pass `confirm` plus `impact` or `reviewed` if requested by the plan. For groups, provide an ordered `targets` array of `node` and `id` pairs. Return the preview’s `id`, `created`, `start`, `end` and the same targets. Key-based changes require a unique `request_id`. See [connection and approval](automation.md).
