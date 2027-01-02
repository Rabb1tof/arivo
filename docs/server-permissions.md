<a id="что-разрешить-arivo-на-сервере"></a>

# Choose what Arivo can do on a server

<!-- arivo-languages -->
**English** · [Русский](server-permissions.ru.md)
<!-- /arivo-languages -->

Permissions are local to each server. On a new installation, select them in the terminal after setting up sign-in. On an agent machine, select them when installing the agent. Only a local administrator can change the limits. Check the saved choices on the server card and in panel settings.

<a id="быстрый-выбор"></a>

## Quick selection

| Installer | Command line | Permissions |
| --- | --- | --- |
| b · Basic panel capabilities | `--profile basic` | Default for a new panel from 0.19.0-rc.1. Install and update apps, use Git and registries, read app logs, create manual backups and monitor the server. |
| 0 · Monitoring only | `--profile observe` | Sign-in, server health, inventory, checks and reports. Default for a new agent. Select explicitly for a monitoring-only panel. |
| p · Apps | `--profile apps` | Run and delete apps, use Git and registries, manage backups and read logs. Add `--enable network` for external addresses. |
| m · All manual actions | `--profile manual` | Includes packages, networking, UFW, SSH, Linux users, data deletion, mounts, reboots and Arivo updates. |
| a · Allow everything | `--profile all` | All capabilities, including automatic deletion, restart and deployment, and issuing write keys that never expire. |

Press **Enter** to keep the current selection. For individual settings, press **c** and enter numbers separated by spaces. Selecting a number again disables that permission. Press **q** to cancel.

**Allow everything gives the panel extensive control of the system.** Use it only on a trusted server. Configure cleanup, restart, automatic deployment and request logging rules separately. New keys default to 90 days. Removing expiry from a write key requires the local `unlimited-writes` permission.

<a id="что-доступно-после-установки"></a>

## What’s available after installation

On a **fresh panel** without permission flags, pressing **Enter** or installing without a terminal selects `basic`. It includes five permissions. If you use individual `--enable` or `--disable` flags without a profile, the starting point is `observe`. To make an exception to the basic profile, specify it explicitly, for example `--profile basic --disable app-logs`. Upgrades and reinstalls preserve the existing file.

| Capability | Available in `basic` | What the owner decides | What the local administrator enables |
| --- | --- | --- | --- |
| Health and diagnostics | General metrics, visible objects, inventory, checks and reports | Select the server and object | `observe` is enough to view them. Logs and management require separate permissions |
| Installation and updates | Internal apps from the catalog, Git and prebuilt images. Start, stop, restart, manually update or roll back your app | Review the launch plan and possible downtime before starting. Check the instance and what will happen to data before deletion | `app-deploy` for deployment and updates. `apps` also permits deletion |
| Connections | Arivo access to selected sources | Confirm how credentials will be used. Decide separately whether to allow branch writes | `connections` for Git and registries, plus `git-write` to write |
| Logs | Logs of verified Arivo apps and their available build logs | Choose the source and export size. Members need separate read and export permissions | `app-logs` for apps. `logs` for the host, including external services. `requests` for request logging |
| Backups | Choose storage, make a manual backup and temporarily test a restore | Save the storage password, check retention and confirm the backup and any interruption | `app-backups` for manual use. `backups` adds scheduling, keeping the test instance and deleting it. `migration` on both servers for transfers |
| External services and containers | View and record load history without restarting anything | Enable history for one service. Delegate management or allow only restart separately for a selected object | `monitoring` for history. Add `services` for control. `compose-link` to [link external Compose projects](deploy.md#external-compose-source) without starting them |
| Public addresses | Inspect addresses and rules only. Apps can run locally | Confirm publication, check the route and plan how to regain access | `network` for domains, proxies and ports. Separate `firewall` for UFW |
| OS, SSH and automation | View available information. Packages, SSH and automation rules stay disabled | Review the plan and confirm the action on the right server | See [individual permissions](#change-permissions-after-installation) |
| Members, API and MCP | Assigned permissions within their scope | Select targets, actions and access duration | The profile issues no new keys or roles. Write access without expiry requires `unlimited-writes` |

The tool bundle and permissions are independent. For instance, `app-deploy` does not install Docker. Prepare missing components on the server. A monitoring-only installation can display charts without granting control. The administrator can add history alone with `sudo arivo settings --enable monitoring`.

<a id="основные-инструменты"></a>

## Essential tools

At the final step, the installer lists available and missing tools. Select **Install essential tools together** to set up Docker Engine, Compose, Buildx, Git, an SSH client, restic and smartmontools. Running the panel in Docker requires the engine and both plugins. In native mode you can skip the bundle and install packages later under **Services → Components** if package management is allowed.

Pass `--with-tools` to install the bundle without a prompt. This flag is independent of panel permissions. The installer uses APT or DNF and starts Docker when required. If the OS repositories lack packages, check the installer message. Existing dependencies stay in place. The bundle neither configures the SSH server nor creates backups.

For these examples, download `install.sh` from a [signed release](https://github.com/Rabb1tof/arivo/releases) of version 0.19.0-rc.1 or later once published and verify its checksum according to the release instructions. The commands assume a first installation with access to the panel via localhost or an SSH tunnel.

```sh
# Basic permissions and tool bundle with local sign-in
sh install.sh panel --native --local --profile basic --with-tools

# Basic permissions plus public access and additional component installation
sh install.sh panel --native --local --profile basic --enable network,packages

# Previous apps profile with deletion and access to all logs
sh install.sh panel --native --local --profile apps --enable network,packages

# Full access with the tool bundle
sh install.sh panel --native --local --profile all --with-tools

# Agents support the same permissions
sh install.sh agent --profile manual --disable reboot,rollback
```

Agent connections also depend on consent to management, a separate update permission and the user or key’s rights. The full MCP specification lists all commands. The executor checks permissions before every operation. A full-access key works within its selected areas and targets, subject to the server’s local permissions. This restriction applies to Arivo calls. The OS administrator retains direct system access.

<a id="как-изменить-выбор-после-установки"></a>

## Change permissions after installation

Connect to the intended server. Verify its name and run `sudo arivo settings`. Changes affect subsequent operations. Work already in progress may finish. The panel updates its status on the next poll.

```sh
sudo arivo settings --show
sudo arivo settings --enable monitoring
sudo arivo settings --enable app-deploy,connections,app-logs,app-backups
sudo arivo settings --enable clients
sudo arivo settings --disable auto-cleanup,auto-restart
```

Use `settings` without `--profile` to change selected capabilities. A profile replaces the entire set. Broad permissions include narrower ones. Disabling `logs` also blocks `app-logs`. Disabling `app-logs` also removes the broader `logs` if active. The same applies to `apps` and `app-deploy`, `backups` and `app-backups`, and `services` and `monitoring`. To keep only history without control, run `sudo arivo settings --disable services --enable monitoring`. The local file `/etc/arivo/permissions.json` belongs to root. Protect it with the other configuration files.

| Permission | What it enables |
| --- | --- |
| `app-deploy` | Install, stop, restart, reconcile, update and roll back an Arivo app without deletion. |
| `app-logs` | Read logs for your apps as verified by installed release data. A container name or linked external project alone is insufficient. If the owner explicitly includes logs in a diagnostic key, the key can read the selected app’s logs over HTTP and MCP. It cannot export logs or read unrelated services. |
| `app-backups` | Configure storage, create a manual backup and test a temporary restore. |
| `monitoring` | Record load history for selected services and containers without issuing commands. |
| `apps` | Install, change, stop and delete apps. Apply templates and app updates. |
| `connections`, `git-write` | Use Git and registry connections. Writing to a separate branch also requires `git-write` and owner consent. |
| `backups`, `migration` | Manage backups and test restores. Enable `migration` on both nodes to transfer data. |
| `logs`, `requests` | Read system logs and separately enable request logging. |
| `compose-link` | [Review and link external Compose projects](deploy.md#external-compose-source). Excludes controlling services, reading arbitrary files and starting workloads. |
| `packages`, `services` | Change system packages and manage services or external containers. |
| `dpkg-recovery` | [Plan and finish dpkg configuration](system-updates.md#finish-dpkg-configuration), including packages unpacked outside Arivo. Also requires `packages` and separate owner confirmation. |
| `network`, `firewall` | `network` covers publishing addresses, domains and proxies. Changing UFW rules or correcting the Fail2ban port requires `firewall`. |
| `route-targets` | With `network`, let the owner [authorize an individual service port](proxy.md#authorize-an-external-port) for Traefik. This grants no service management. An upgrade preserves the previous list of permissions. |
| `ssh`, `linux-users` | Temporary SSH access and separate management of Linux accounts. Manage Arivo members in the panel. |
| `ssh-admin` | [Configure OpenSSH](ssh.md), [change the SSH port](ssh.md#change-the-ssh-port), manage named keys, diagnose sign-ins and end sessions. Saving settings requires a new independent sign-in. |
| `ssh-password` | Set or replace a password for a regular user created through Arivo. Also requires `linux-users`. |
| `ssh-mfa` | SSH second factor. Also requires `ssh-admin`. |
| `ssh-protection` | SSH sign-in alerts, diagnostics and supported Fail2ban controls. [Correcting the rule port](ssh.md#correct-the-fail2ban-port) also requires `firewall`. Changing it together with SSH requires `ssh-admin` as well. Installing the package requires `packages`. |
| `ssh-terminal` | Web terminal over a secure connection with explicit Linux sign-in. |
| `clients` | List, issue and revoke Outline and Headscale client access. |
| `mount`, `cleanup`, `reboot` | Mount prepared partitions, delete selected files and reboot the machine. |
| `host-cleanup` | [System journal, service logs, APT cache and selected app directories](services-storage.md#selective-cleanup). Deletion also requires `cleanup`, with `auto-cleanup` for scheduled deletion. |
| `updates`, `rollback` | Install Arivo updates and manually return to a compatible version in the panel. |
| `auto-deploy`, `auto-cleanup`, `auto-restart` | Additional permissions for automatic deployment, cleanup and restart. These also require `app-deploy` (or `apps`), `cleanup` or `services` respectively. |
| `unlimited-writes` | On the panel server, permits issuing write keys without expiry. You can remove expiry from read-only keys separately. |

On a fresh installation, `manual` and `all` include these SSH capabilities. For selected actions only, open the individual permission list. Granting configuration access alone leaves sign-in rules intact and starts no terminal or network listener.

<a id="если-панель-уже-была-установлена"></a>

## Existing installations

When upgrading from permission formats 1–3, `dpkg-recovery` stays off. You can still view dpkg status and run normal updates with `packages`. To finish configuration, update the agent and executor on the target node and run `sudo arivo settings --enable packages,dpkg-recovery` there. Explicitly selecting `manual` or `all` again enables both permissions. To retain package management without recovery, run `sudo arivo settings --disable dpkg-recovery`.

An upgrade from 0.18.0-rc.1 preserves permissions. The new `host-cleanup` permission stays off. To use the new cleanup sources, run `sudo arivo settings --enable host-cleanup` on the intended server and refresh the panel status. Granting this permission alone starts no cleanup.

Upgrading from 0.17 preserves local choices. Five new SSH permissions stay disabled even if you previously selected full access. Check the list on each machine. For example, `sudo arivo settings --enable ssh-admin` adds settings and key management while keeping your other choices.

Upgrades preserve sign-in methods, active accounts and previously available operations. New capabilities stay off. For instance, to support Outline and Headscale clients on an upgraded node, enable `clients`. Review the list with `sudo arivo settings` and save your selection. If Arivo cannot identify the original version, monitoring and access recovery remain available. Check permissions manually on the server. Reinstalling does not broaden existing permissions.

To change both version and launch mode, use two steps. Install the new version in the existing mode first and verify sign-in. Then run `sudo arivo install --docker` or `sudo arivo install --native`. [Update and recovery](release-channels.md).
