<a id="шаблоны-приложений"></a>

# App templates

<!-- arivo-languages -->
**English** · [Русский](templates.ru.md)
<!-- /arivo-languages -->

Select a server in the sidebar. Under **Projects → Templates**, search for an app by name or purpose. **Projects → Deploy → From a template** opens the same catalog. Remote installation requires an agent that supports templates and permission to manage that server.

The **Mine** tab shows [personal templates](project-templates.md). Create them from running projects. Official catalog updates leave them intact.

<a id="до-запуска"></a>

## Before launch

1. Check architecture, free space and proxy mode. The **Fits this server** filter uses server information available to the panel. CPU, RAM and disk figures on cards are estimates for small installations. Allow separately for data growth, backups and load from other apps. Hard limits in Advanced mode apply per container.
2. Enter a project name. Apps marked HTTPS require a primary domain. Configure DNS and [Caddy or Traefik](proxy.md). Without a proxy, choose apps with local access or direct ports.
3. If **Image tag** is available, check the repository and tag. Use the suggested template tag or enter a tag from that repository. Arivo keeps this choice for this instance. To use different versions in one project, install each instance separately.
4. Save generated passwords and keys in a password manager. The browser generates values for a new installation. Keep the tab open without reloading until you save them. After installation, the panel shows only variable names. Prefer HTTPS or SSH for panel access.
5. Review the services, images, ports and addresses. For a selected tag, check the exact images under **Images to install** before choosing **Confirm launch**. The server needs access to the registry to verify them, even for cached images. Installation requires Docker Engine and a Compose plugin supporting `configs.content`. Plainstats also needs Git and Buildx.
6. If the app offers first-owner registration, complete it before publishing. For apps that require a domain, restrict initial access at the provider and create the owner immediately. You can reach admin interfaces through a tunnel. For port 51821, run `ssh -N -L 127.0.0.1:51821:127.0.0.1:51821 user@server`. Substitute the SSH username and VPS address, then open `http://localhost:51821`.

<a id="теги-образов"></a>

## Image tags

Starting with 0.20.0-rc.1, the owner can select a tag on a compatible server with [app deployment permission](server-permissions.md). Update the panel, then the agent and executor. Older agents retain the catalog workflow. Existing instances keep their images and settings until you [review and confirm an update](catalog.md#update-one-installation).

Enter just the tag, for example `v0.14.3` or `17.12-alpine`. Keep prefixes and variants. Use up to 128 ASCII letters, digits, underscores, dots or hyphens. Start with a letter, digit or underscore. Arivo gets the repository from the recipe.

**New installation** below shows what the wizard fills in for the bundled templates. `latest` is a literal registry tag. Its publisher can change it at any time. If it is unavailable or incompatible with this server, select the suggested tag or enter a compatible one and review again. Arivo keeps the reviewed images through restarts, settings changes and catalog refreshes.

| Template | New installation | Compatibility and related services |
| --- | --- | --- |
| 3x-ui | `latest` | Keep the panel and client ports compatible with the template. |
| Adminer | `latest` | Use the standalone server. FastCGI images require another setup. |
| File Browser | `latest` | Keep the standard image. The template supplies its own entrypoint and excludes `s6`. |
| Gitea | `latest` | Keep the standard image with `/data`. Rootless images use different paths. |
| GOST | `latest` | Choose a version compatible with the template’s JSON configuration. |
| IT-Tools | `latest` | Tags containing a date and commit hash have no automatic version order. |
| Open WebUI | `latest` | [The rolling build follows main](https://docs.openwebui.com/getting-started/quick-start/). Choose a version for a release. The template excludes CUDA, ROCm and bundled Ollama images. |
| Telemt | `latest` | Check compatibility with the supplied TOML configuration. |
| Umami | `latest` | Update the app and keep its PostgreSQL image. |
| Vaultwarden | `latest` | Retain the data volume and check registration settings. |
| n8n | Template tag | `app` and `runner` need the [same full version](https://docs.n8n.io/hosting/configuration/task-runners/) from 1.111.0 onward. PostgreSQL keeps its image. |
| Immich | Template tag | `app` and `immich-machine-learning` use the same full CPU release tag. Keep PostgreSQL and Valkey. [Downgrades are unsupported](https://docs.immich.app/install/upgrading/). |
| Nextcloud | Template tag | Keep the Apache variant and MariaDB image. Same-major upgrades only. Plan [major upgrades](https://docs.nextcloud.com/server/latest/admin_manual/maintenance/upgrade.html) separately. |
| WordPress | Template tag | Keep the same PHP and Apache variant and MariaDB image. [Existing core files](https://github.com/docker-library/wordpress/blob/master/docker-entrypoint.sh#L25-L53) can remain on the volume. Check for an upgrade in WordPress. |
| Uptime Kuma | Template tag | Stay on the current major version. For 2.x you can also choose `2`. [The deprecated latest tag points to v1](https://github.com/louislam/uptime-kuma/wiki/Docker-Tags). |
| Outline Server | Template tag | AMD64 only. Use a compatible tag such as the suggested version. Arivo excludes `latest`. |
| PostgreSQL | Template tag | Keep the major version and Alpine variant. [PostgreSQL 18 changed the data mount](https://github.com/docker-library/docs/blob/master/postgres/README.md#pgdata). |
| MariaDB | Template tag | Stay on the same major and minor branch, for example `11.8.x`. |
| Redis | Template tag | Keep the major version, Alpine variant and data mount. |
| WireGuard · wg-easy | Catalog only | The recipe pins the image digest and fixes network permissions. |
| AmneziaWG | Catalog only | The recipe pins the AMD64 image and requires TUN. |
| Headscale | Catalog only | Use the signed image pin and the supplied network configuration. |
| AdGuard Home | Catalog only | The recipe pins both AdGuard Home and CoreDNS. |
| Plainstats | Source build | Arivo supplies the verified Git revision. |

An image-only change covers `app` and the linked services listed above. Other services retain their exact image IDs. A digest pin on any image in the selected group requires the catalog workflow. For standalone databases, keep the same numeric tag format, variant and volume layout. Arivo blocks aliases, downgrades and unverifiable database transitions. Prepare data migrations separately.

**Existing Immich installations.** New installations mount the PostgreSQL 19 volume at `/var/lib/postgresql` so it includes `19/docker`. A previous mount at `/var/lib/postgresql/data` may leave the working database on a separate anonymous volume. Before replacing or removing a container, verify the live data directory and its actual mount, make a database backup and test a restore. Arivo blocks changes that would detach the old storage, including a stop, restart or removal with data retention. Plan the data transfer separately.

**Reusing saved volumes.** For templates with selectable images, Arivo checks the previous tag, the exact image IDs of all services and the storage layout before starting a manual reinstall. Even the same tag can now point at another image. Reinstall the original tag with the same database layout and credentials. Verify a backup before reviewing any upgrade. An older removal record may lack that information. In that case, keep the volumes and restore a verified backup under a new instance name.

<a id="vpn-и-прокси"></a>

## VPN and proxies

Client ports listen only on the server by default. For external access explicitly select all IPv4 addresses and confirm the preview. For a VPS behind NAT, specify the external address for clients and check forwarding at the provider. Configure [direct bindings and UFW](ports.md) separately. Docker may bypass inbound UFW rules. Keep HTTP management interfaces off the public internet.

| Template | Setup |
| --- | --- |
| [WireGuard · wg-easy](https://wg-easy.github.io/wg-easy/) | Clients default to UDP 51820. The panel uses internal TCP 51821. Username `admin`, password `INIT_PASSWORD`. The host must support WireGuard. Initial settings apply when the database is created. Change existing client settings in wg-easy. |
| [AmneziaWG](https://github.com/YokiToki/awg-easy) | Third-party AWG Easy interface for AMD64. Defaults to UDP 51822 for clients and TCP 51821 for the panel. Requires `/dev/net/tun`. Enter `ADMIN_PASSWORD`, create a client in AWG Easy and download the profile or open its QR code. |
| [Outline Server](https://github.com/OutlineFoundation/outline-server) | AMD64. Keys use the same TCP and UDP port number, default 18388. The API is local to the server, default port 19091. Save `SB_API_PREFIX`. |
| [Telegram · Telemt](https://github.com/telemt/telemt) | MTProxy in Secure mode. Client TCP port defaults to 8443. When publishing, save the link or QR code from the preview. The link contains a secret. To rotate it, replace `TG_SECRET` with 32 random hexadecimal characters and update the instance. |
| [3x-ui](https://github.com/MHSanaei/3x-ui) | For personal use only as recommended by its authors. The web panel uses TCP 2053, username `admin` and `ADMIN_PASSWORD` on first launch. Built-in Fail2ban is disabled. Create an inbound connection in 3x-ui on the same internal port as in the template. On Traefik use [a separate SNI name on 443](proxy.md#share-port-443-between-websites-and-tcp) or [REALITY and a website on the same name](proxy.md#one-domain-for-3x-ui-and-a-website). |
| [GOST](https://gost.run/en/) | HTTP or SOCKS5 on TCP 1080 with mandatory authentication. Username `arivo`, password `PROXY_PASSWORD`. Transmit credentials over a trusted network or SSH. |
| [Headscale](https://headscale.net/stable/setup/requirements/) | Coordinator for Tailscale clients. One HTTPS domain, TCP 443 and a proxy on this server. App port 8080 stays inside Docker. [Connect the first device](#headscale). |

Open **Clients** on the running Outline or Headscale instance card. [Learn how to grant and revoke access and compare supported features](clients.md).

To connect **Outline Manager**, open the new instance card. Start the suggested SSH tunnel, expand **Connect Outline Manager** and enter your saved `SB_API_PREFIX`. Copy the JSON into Outline Manager. Arivo adds the local URL and certificate fingerprint. Once the volume is initialized, coordinate changes to the address and port for keys with Outline’s own settings. Save data and key settings before moving servers. Reconnect Manager after a certificate change.

Only the built-in wg-easy and AmneziaWG templates receive `NET_ADMIN` in the container’s network namespace. AmneziaWG also receives TUN. Both images are pinned by digest. Arivo grants neither `SYS_MODULE`, host networking nor Docker socket access. Installation loads no kernel modules on the host.

### Headscale

1. Select **VPN and proxies → Headscale**. Assign one domain. For external access, point it to the server with Caddy or Traefik. If using an external proxy, verify it supports [connection upgrades through POST](https://headscale.net/stable/ref/integration/reverse-proxy/). For a local `.test` name, trust the certificate on each device.
2. Launch the template and select **Check HTTPS** on the instance card. This verifies the certificate and the `/health` response through the proxy on the server. Also check that the device can reach the domain. Metrics and gRPC listen only inside the container. Built-in DERP is off and the public Tailscale relay map is used.
3. Open **Clients** on the Headscale card. Create a user or select an existing one and choose **Issue invitation**. The owner sees a one-time key valid for 10 minutes. Store it on the device in a file accessible only to the owner. [Client management](clients.md) requires agent 0.17.0 or later. For older versions expand **Connect the first device → Get an invitation over SSH**.
4. On the new Linux device with a Tailscale client, specify your domain and file path. After a successful connection, delete the file. Check the device with `tailscale status`.

```sh
sudo tailscale up --login-server=https://vpn.example.org --auth-key=file:/run/user/1000/headscale-key --accept-dns=false
```

See [Headscale registration methods](https://headscale.net/stable/ref/registration/). Restarts and updates preserve the SQLite database and keys on volume `data`. The template leaves the client’s DNS settings intact.

## AdGuard Home

1. In the template catalog, choose **Network → AdGuard Home**. Supply a private IPv4 address or a VPN address from `100.64.0.0/10` on a LAN or VPN interface available on this server. Set rules separately for each server.
2. Enter comma-separated device addresses or subnets, for example `10.70.0.2, 192.168.10.0/24`. Start with one specific device. Allow for NAT. If nodes share a gateway, check the address the service sees. Confirm the selected IP addresses and TCP/UDP 53. On conflict, choose another private address. Arivo preserves the system resolver.
3. Save the initial password and review allowed clients in the preview. Sign in through the SSH tunnel on the card with username `admin`. The web panel is published only on localhost. Configuration and working data persist in separate volumes `settings` and `work`. Reusing the volume retains the previous password.
4. Configure filters and upstream DNS in AdGuard Home. Keep the internal DNS binding `127.0.0.1:5353`. [CoreDNS with separate access rules](https://coredns.io/plugins/acl/) runs in front of the service, so AdGuard sees a local sender. Edit applicable networks in **Network → Ports → Edit DNS rules**.
5. Run both queries from an allowed device. Verify that a device outside the list receives no responses. Only then configure devices to use this DNS address.

```sh
dig @10.70.0.1 example.org
dig +tcp @10.70.0.1 example.org
```

CoreDNS runs in the container network with a read-only filesystem. The pinned image retains a single Linux capability, `NET_BIND_SERVICE`. AdGuard Home gets no additional permissions.

Never direct internet traffic to this address or open the port to everyone in the firewall. If devices already use this DNS service, switch them to another resolver before removing it. [Binding and rule details](ports.md#dns-for-a-home-network-or-vpn).

<a id="остальные-приложения"></a>

## Other apps

| Purpose | Templates | Details |
| --- | --- | --- |
| Monitoring and analytics | Uptime Kuma, Umami, Plainstats | Umami gets a separate PostgreSQL database. Change its default password before publishing. Plainstats builds from a verified commit and uses username `admin`. |
| Automation | n8n | PostgreSQL, separate task runner and HTTPS webhook address. Store `N8N_ENCRYPTION_KEY` with the backup. |
| Development | Gitea, IT-Tools, Open WebUI | Gitea uses Git over HTTPS. Open WebUI starts without a local model. Connect a provider in the app. |
| Websites and files | WordPress, Nextcloud, File Browser | WordPress and Nextcloud each get a separate MariaDB. Nextcloud and File Browser use username `admin`. File Browser sees a dedicated data volume. |
| Passwords | Vaultwarden | Requires HTTPS. Registration is off. If you enabled it to create the first account, restore `SIGNUPS_ALLOWED=false` in variables and update the instance. |
| Photos | Immich | Includes PostgreSQL with VectorChord, Valkey and CPU photo processing. Estimate space for the library and cache separately. |
| Databases | PostgreSQL, MariaDB, Redis | Local TCP ports 5432, 3306 and 6379 respectively. SQL database and username `app`, Redis username `default`. Copy the connection string in the preview. |
| Administration | Adminer | Local access and SSH only. The container reaches addresses on its own network. Inside a container, `127.0.0.1` refers to that container. |

Standalone databases listen on server loopback. A client on the same server can use the connection string. A container in another project needs a separately configured link between networks. Combined templates connect to their own database internally without publishing its port.

<a id="первый-шаг-после-установки"></a>

## First step after installation

Open the installed instance under **Projects**. The **First step** card shows what to do in the current state.

- For a site, check publication and [DNS and HTTPS](domains.md). The site link appears after route and response verification. For local access, open the SSH tunnel instructions.
- For Outline and Headscale, go to Clients. With the appropriate permissions, create an invitation or key there. For WireGuard and 3x-ui, sign in to the app console with your saved credentials.
- For a database or Telegram, use the saved secret. The card cannot display it again. For a bot without a website, check the process and log.

For publication awaiting reconciliation, refresh that instance’s status. You can sign in without reinstalling. Expand **Data and updates** to check volumes and the installed revision. If it differs from the current template, verify storage layout and the [backup](backups.md) first.

<a id="обновление-и-данные"></a>

## Updates and data

A project can contain several isolated instances. Under **Launch settings**, review configuration, change the relevant variables and confirm a new preview. Some apps apply initial passwords, addresses and ports only on first initialization. Editing a variable leaves an existing database password unchanged.

Before updating, take a consistent backup including the database dump, files and app keys. Release rollback cannot reverse data migrations. When moving to another VPS, transfer volume data separately. [Manage and move instances](servers.md#move-an-instance).

<a id="для-разработчиков"></a>

## For developers

Each `templates/<id>/` directory contains `compose.yaml`. The `x-arivo` extension stores card and form settings. See [src/templates.rs](../src/templates.rs) for embedded files, input checks and additional permissions. The executor compares contents with the built-in version. Editing arbitrary YAML from Git or local files cannot grant special template capabilities.

Some icons come from [Simple Icons 16.41.0](https://github.com/simple-icons/simple-icons) under CC0. Others use built-in Arivo symbols. Browsers load icons from the panel server.
