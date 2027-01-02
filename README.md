<p align="center">
  <img src="./web/panel.svg" width="72" height="72" alt="">
</p>

<h1 align="center">Arivo</h1>

<!-- arivo-languages -->
**English** · [Русский](README.ru.md)
<!-- /arivo-languages -->

<p align="center">Manage Linux servers, apps and access from one panel.</p>
<p align="center">
  <a href="https://github.com/Rabb1tof/arivo/releases/latest"><img alt="Stable release" src="https://img.shields.io/github/v/release/Rabb1tof/arivo?label=stable&amp;color=147d64"></a>
  <a href="https://github.com/Rabb1tof/arivo/releases/tag/v0.20.0-rc.2"><img alt="Preview 0.20.0-rc.2" src="https://img.shields.io/badge/preview-0.20.0--rc.2-e47634"></a>
  <a href="https://github.com/Rabb1tof/arivo/actions/workflows/ci.yml?query=branch%3Amain"><img alt="Checks on main" src="https://github.com/Rabb1tof/arivo/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="./LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-465775"></a>
</p>
<p align="center">
  <a href="#installation">Install</a> ·
  <a href="./docs/README.md">Documentation</a> ·
  <a href="./docs/templates.md">Catalog</a> ·
  <a href="./CHANGELOG.md">What’s new</a> ·
  <a href="./docs/roadmap.md">Roadmap</a>
</p>

![Server overview with the server selector, load charts and running projects](docs/overview.png)

*This earlier screenshot shows the Russian interface. In 0.20.0-rc.2, [choose English, Russian or German](docs/languages.md) separately for your account and each notification destination.*

Arivo runs on your server. Use the panel to monitor load and service health, deploy apps from Git, container images or local files, and manage updates and backups. You can connect multiple servers to one panel.

> [!NOTE]
> **Prerelease 0.20.0-rc.2** reduces CPU use during SSH monitoring, improves page recovery and adds details to update alerts. You can choose [image tags per instance](docs/templates.md#image-tags), review related services together and manage [Traefik routes](docs/proxy.md#traefik-routes-on-one-server) for an entire server. The optional Dashboard uses your panel session. Back up your configuration, database and app data before upgrading. [Check upgrade and rollback requirements](docs/release-channels.md#upgrade-to-0200-rc2).

<a id="установка"></a>

## Installation

You need Linux with systemd and cgroup v2 on x86_64 or ARM64, sudo access, curl, OpenSSL 3 and gzip. [Check requirements and select a proxy and permissions](docs/installation.md).

**Latest stable release**

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh
```

**Prerelease 0.20.0-rc.2** · for a test server once [the release is published](https://github.com/Rabb1tof/arivo/releases/tag/v0.20.0-rc.2)

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/download/v0.20.0-rc.2/install.sh | sh
```

Both commands run a script from GitHub. To verify it first, use the command with a pinned checksum in the [release description](https://github.com/Rabb1tof/arivo/releases).

<details>
<summary>Install in Docker, connect an agent or preview removal</summary>

Run the stable panel in a container.

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh -s -- --docker
```

For a second server, first create an invitation in **Servers**. On the stable channel, install the agent with the following command. For a prerelease, use the exact version in the invitation.

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh -s -- agent
```

Preview what uninstalling the stable release would affect.

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/uninstall.sh | sh -s -- --dry-run
```

[Connect an agent](docs/servers.md) · [Keep your apps when removing Arivo](docs/operations.md#removal)

</details>

<a id="первый-вход"></a>

## First sign-in

1. Open the address printed in the terminal. In local mode, run the displayed SSH command on your computer and leave the window open.
2. Enter the one-time owner code within 10 minutes. Before registration you can generate a new code with `sudo arivo setup-code`.
3. Choose a sign-in method. In the preview, select a server at the top of the menu and open **Servers**. For a monitoring-only installation, a local administrator can change permissions with `sudo arivo settings`.

<a id="что-хотите-сделать"></a>

## What would you like to do?

| Task | Where to start |
| --- | --- |
| Run a packaged app | [Projects → Templates](docs/templates.md) |
| Deploy a private repository | [Shared Git connection or a key for one project](docs/deploy.md#private-repositories-and-images) |
| Install an app without Git | [Image, Compose file or Linux program](docs/deploy.md#deploy-without-git) |
| Inspect a running Compose project | [Containers and logs](docs/services-storage.md#inspect-external-compose) · [Link without restarting](docs/operations.md#link-external-compose) |
| Grant a colleague access | [Arivo members and Linux users](docs/accounts.md) · [SSH](docs/ssh.md) |
| Add your own SSH key | [Linux users → Add SSH key](docs/ssh.md#issue-a-key) · [Web terminal](docs/ssh.md#terminal) |
| Free disk space | [Clean up logs and files](docs/services-storage.md#selective-cleanup) · [Docker and Compose logs](docs/deploy.md#docker-and-compose-log-rotation) |
| See who requested a domain | [Log → Requests](docs/maintenance.md#request-log) |
| Connect a domain or open a port | [HTTPS](docs/domains.md) · [Proxy](docs/proxy.md) · [TCP, UDP and UFW](docs/ports.md) |
| Update the system or panel | [Packages and apps](docs/system-updates.md) · [Panel and agents](docs/release-channels.md) |
| Protect your data | [Backups and restore checks](docs/backups.md) |
| Set up automation | [API, MCP and approvals](docs/automation.md) · [Jobs](docs/maintenance.md) |

[All guides](docs/README.md) · [Development and testing](docs/development.md) · [Report a problem](https://github.com/Rabb1tof/arivo/issues/new/choose) · [MIT](LICENSE)
