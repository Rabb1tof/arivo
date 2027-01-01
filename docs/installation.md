<a id="установка"></a>

# Installation

<!-- arivo-languages -->
**English** · [Русский](installation.ru.md)
<!-- /arivo-languages -->

Connect to the server over SSH. The following command selects the latest **stable** release.

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh
```

To test **0.20.0-rc.1** after publication, use the command for [that exact tag](https://github.com/Rabb1tof/arivo/releases/tag/v0.20.0-rc.1). On an existing server, check the [upgrade steps](release-channels.md#upgrade-to-0200-rc1) and [channel selection](release-channels.md) first.

The 0.20.0-rc.1 installer defaults to English. Pass `--language ru` for Russian or `--language de` for German. [Choose a language before and after signing in](languages.md).

The interactive installer offers two ways to run Arivo.

| Choice | How Arivo runs |
| --- | --- |
| **1. Native** | A systemd service runs the signed binary directly. The panel can run without Docker. |
| **2. Docker** | The web panel runs in the `arivo-panel` container. The installer adds Docker Engine, Compose and Buildx if needed. |

Next, choose how this server accepts requests. You can change this later in **Network → Proxy**. Other servers keep their settings.

| Mode | When to use it |
| --- | --- |
| **1. Caddy** | The default for websites and APIs with automatic HTTPS. |
| **2. Traefik** | [Server routes](proxy.md#traefik-routes-on-one-server) for sites, HTTP paths, TCP, UDP and 3x-ui. Press **Enter** at the first interactive installation to leave Dashboard off. |
| **3. No proxy** | Bots and direct ports. By default, only the server itself can reach its apps. Enable access by IP separately. |

Configure access to the panel in a separate step. Without a proxy you can keep the SSH tunnel or explicitly enable HTTP on one IPv4 address. **HTTP sends your owner code, password and session in clear text.** Use SSH or HTTPS on a VPS. [Choose a proxy, set installation options and restore previous settings](proxy.md).

With Caddy or Traefik and a private IPv4 address, choose **1** for localhost and HTTPS by IP, or **2** for localhost or SSH only. After checking the signature and checksums, the installer prints the **panel address and one-time owner code**. If port 8731 is busy, the installer selects a free port.

To select Docker immediately, run the following command.

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh -s -- --docker
```

Use `--native` for a native installation. A first installation without a terminal defaults to native. Running the installer again without a flag keeps the current mode. To change both the version and the mode, update the panel in the existing mode first and verify that you can sign in. Then run `sudo arivo install --docker` or `sudo arivo install --native`.

<a id="разрешения-и-инструменты"></a>

### Permissions and tools

Starting with 0.19.0-rc.1, press **Enter** on a new panel to select **b · Basic panel capabilities**. You get the same permissions without a terminal or explicit flags. You can run apps without deleting them or exposing them publicly, connect to Git and registries, read app logs, make manual backups and monitor the server. New agents default to monitoring only. To install the panel in this mode, select **0** or use `--profile observe`.

Choose **c** to set individual permissions. Profile **p** also allows deleting apps and reading system logs. Profile **m** enables all manual actions. **a · Allow everything** includes automation and issuing write keys that never expire. Configure automation rules separately. [Compare permissions and confirmations](server-permissions.md#whats-available-after-installation).

The next option, **Install essential tools**, adds any missing components among Docker Engine, Compose, Buildx, Git, the SSH client, restic and smartmontools. You can choose permissions and package installation independently.

Example for a first prerelease installation with basic permissions and tools. Check that the tag has been published before running it. Access the panel locally or through an SSH tunnel.

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/download/v0.20.0-rc.1/install.sh | sh -s -- panel --native --local --profile basic --with-tools
```

Set permissions locally on each node with `sudo arivo settings`. [Profiles, individual actions and upgrades](server-permissions.md).

| What you need | Requirements |
| --- | --- |
| Server | Linux with systemd and cgroup v2. Tested on Ubuntu 24.04 |
| CPU | x86_64 or ARM64 (aarch64) |
| Installation | A user with sudo or root access, curl, OpenSSL 3, gzip, basic Linux utilities and at least 100 MiB free |
| Apps | Git for repositories, Docker and the Compose plugin for container projects |

<a id="как-работает-контейнерная-установка"></a>

### How a container installation works

Docker mode requires Linux with a local Docker Engine and systemd. Both modes keep the Arivo CLI and executor on the host. The container runs as `arivo` on the host network, with a read-only filesystem and no additional privileges. It receives the signed executable, data directory and Arivo executor socket. The web panel has no access to the Docker socket or the system bus.

The executor runs apps on the host. You can see them with `docker ps` or `systemctl`. They keep running while you replace the panel. This needs neither nested Docker nor a separate Arivo image download. Running the binary alone in an arbitrary container without the executor is suitable only for a demo.

**If Ubuntu itself runs in a container**, nested Docker may fail to build images. For an `overlay` error involving `upperdir`, run `findmnt -T /var/lib/containerd -o FSTYPE,TARGET`. If you see `overlay`, use a separate Linux VM or prepare two persistent volumes for the outer container on a compatible partition at `/var/lib/containerd` and `/var/lib/docker`. Stop writes and move the contents of both directories before mounting the volumes. An empty volume hides the existing contents. See the [Docker documentation](https://docs.docker.com/engine/storage/drivers/overlayfs-driver/) and [OrbStack Linux machine guide](https://docs.orbstack.dev/machines/).

Automatic dependency installation supports Ubuntu and Debian with APT, and Fedora, RHEL, CentOS, Rocky Linux and AlmaLinux with DNF. Tests on Ubuntu 24.04 cover adding missing packages and reusing a working Docker installation. If local repositories lack suitable packages, the installer can add Docker’s official repository. On other systems, install Docker Engine, Compose v2 and Buildx first. Docker mode uses the static build from the release.

<details>
<summary>Private access, a custom port and installer verification</summary>

Add `--local` for localhost and SSH tunneling only. Choose the initial port with `--port`.

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh -s -- --local --port 8731
```

The short command runs a script from GitHub over HTTPS. To verify the script **before running it**, copy the command with a pinned SHA-256 from the [release description](https://github.com/Rabb1tof/arivo/releases). It also provides archives for both architectures, signed manifests and `SHA256SUMS`. The repository contains the [public signing key](../packaging/release.pub).

</details>

<a id="первый-вход"></a>

## First sign-in

1. Open the address printed in the terminal. Use localhost on the same machine or the [IP link](#sign-in-by-ip) on a LAN. For SSH, run the displayed `ssh -N` command on your computer and leave the terminal open.
2. Enter the one-time code. It expires in **10 minutes** and stops working after its first use.
3. Choose a **passkey**, **password and 2FA**, or **password only**. Passkeys require an HTTPS domain or `localhost`. Both password options work by IP.

A session lasts up to 12 hours in the same tab and survives page reloads. A new 2FA code does not end it. Since 0.2.1, the tab automatically loads the new interface after a build change. If a form contains unsaved input, Arivo warns that a reload will discard it and asks before proceeding. Manually refresh a tab opened on an older version once. If you lose your passkey, run `sudo arivo setup-code --recover` on the server, refresh the page and choose recovery with the code from SSH. Completing setup replaces the old sign-in methods.

If your setup code expired or was replaced, run `sudo arivo setup-code`. Only the latest code works. After creating the owner, open **Settings → Access** to change your password, enable or disable 2FA, or add or remove a passkey. Confirm with your current password and second factor if enabled, or use a registered passkey. A change ends other sessions. After signing in with 2FA, wait for the next code.

For HTTPS on a public IP address, the installer asks you to accept the Let’s Encrypt terms. Port 80 or 443 must be reachable from outside for address validation. If certificate issuance fails, Arivo retains local access and displays a tunnel command. You can sign in without buying a domain or changing an existing proxy.

If UFW is active and blocks incoming connections by default, the installer asks separately about certificate validation and opening HTTPS for the panel. It shows the ports and IP address. Arivo adds the panel rule only after HTTPS verification succeeds. If you decline or verification fails, use the SSH instructions in the terminal. After fixing the cause, repeat installation in the same mode or run `sudo arivo install --public-ip <server-IP>` with the server address. The owner settings survive. To see error details, run `sudo journalctl -u arivo-cert.service -n 20 --no-pager`.

<a id="команда-api-и-mcp"></a>

## Team, API and MCP

Invite users in **Settings → Access → Arivo users and groups**. In **Settings → Access → API and MCP keys**, create a separate key for your agent. Select the servers, projects and operations it can access. The default lifetime is 90 days. The bell shows notifications and requests for approval.

[Arivo and Linux users and groups](accounts.md) · [Examples of API calls, connecting MCP and installing Uptime Kuma](automation.md).

<a id="вход-по-ip"></a>

## Sign in by IP

With public HTTPS, adding a domain keeps IP sign-in enabled if it was already on. Open **Settings → Addresses → Allow IP sign-in** from a verified domain or localhost. Disabling it ends sessions on the public IP. Connected domains remain available. Upgrading preserves your choice to disable IP sign-in.

**Private networks.** If you chose option **1**, Arivo provides two links. A new unattended installation on a machine with a private IPv4 address also defaults to this mode. Use the port printed by the installer.

For an existing panel, open **localhost → Settings → Addresses → Enable HTTPS by IP** and confirm. A direct link appears there. The same button disables it without restarting the panel or ending your local session.

| Where you connect from | Example address |
| --- | --- |
| On the computer running the panel | `http://localhost:8731` |
| Another device on your home network | `https://192.168.1.10:8731` |
| The private address of a VM | `https://172.20.100.4:8731` |

Sign in by IP with a username and password, optionally with 2FA. For a passkey use `localhost` or an HTTPS domain. If you registered only a passkey, [recover access](#first-sign-in) before switching to password sign-in.

Arivo issues a local certificate. **Before entering a password or code on another device, compare the SHA-256 fingerprint with the one on a trusted localhost connection or in the installation terminal.** If your browser does not trust the certificate, open Panel address from localhost, download the **trust certificate**, verify its separate fingerprint and import it into the device’s trusted certificate authorities. Never import it if the fingerprints differ. Arivo leaves your device’s trust store untouched. Verify fingerprints again after an IP change or certificate reissue.

The local HTTPS link accepts connections only from private IPv4 addresses. On a computer with multiple networks, Arivo uses the address of the default route. If it cannot determine the address, localhost remains available. Use `--local` to install with access only from localhost or a tunnel.

<details>
<summary>Manage access from the terminal</summary>

| Task | Command on the server |
| --- | --- |
| Upgrade version 0.1.0 and enable private IP sign-in | `sudo arivo update && sudo arivo lan` |
| Show links and fingerprint | `sudo arivo lan --status` |
| Enable IP access after installing locally | `sudo arivo lan` |
| Keep only the local port | `sudo arivo lan --off` |

Changing the mode with `arivo lan` restarts the panel. Changing it in the interface keeps your local session. Updates and reinstalls preserve the previous settings.

</details>

<details>
<summary>Open the panel through port forwarding</summary>

If the server is behind NAT, an address on its virtual network alone may be insufficient. On the host or router, forward the panel port to its private IP and allow connections only from a trusted network.

From localhost, open **Settings → Addresses → Additional address for port forwarding**. Enter the host’s private IPv4 address, select **Update certificate** and check the fingerprint on the first connection to the new address. During installation you can pass the same address with `--lan-host 192.168.1.10`. Recheck forwarding after an IP change.

</details>

[← All guides](README.md) · [Home](../README.md)
