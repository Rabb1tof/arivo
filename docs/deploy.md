<a id="развёртывание-приложений"></a>

# Deploy apps

<!-- arivo-languages -->
**English** · [Русский](deploy.ru.md)
<!-- /arivo-languages -->

[Private repositories](#private-repositories-and-images) · [Without Git](#deploy-without-git) · [Update from Git](#update-from-git)

When you choose a server and source, the wizard [checks required components](system-updates.md). If Git, the OpenSSH client, Docker or Compose is missing, open the installation plan directly in the wizard. Your input stays in the form.

For a packaged app, open **Projects → Templates** or choose **From a template** in the deployment wizard. The catalog contains 24 apps including n8n, WordPress, PostgreSQL, Headscale, AdGuard Home, WireGuard, AmneziaWG, Outline Server and Telegram proxies. Select a server and app, save generated secrets and check ports before launching. [Catalog, requirements and first sign-in](templates.md).

For your own Docker images and the main Compose service, **Advanced** mode offers [additional direct TCP and UDP ports](ports.md). These leave UFW rules unchanged.

**Projects → Deploy** opens in simple mode. Specify the source and choose how to run it. **Advanced** mode exposes additional settings. You can switch modes without losing values. For Git, specify the HTTPS URL, branch and optional directory. **Detect from files** suggests options without starting a build.

You can leave the page after launch. A task indicator stays in the panel and links to the instance. Reloading the tab asks the server for current task status.

<a id="приватные-репозитории-и-образы"></a>

## Private repositories and images

1. Under **Projects → Deploy**, specify the server and project name. Choose **From Git**, paste an HTTPS or SSH repository URL and select **Detect from files**. That is enough for a public HTTPS repository.
2. For **multiple GitHub.com repositories**, open **Settings → Set up Git → Connect GitHub** or **Integrations → Git and registries → Connect GitHub**. Select the server and follow the link to create a token for the required repositories with Contents → Read-only. Select **Check and save**. In the From Git wizard, open **My repositories** and choose a private repository. Use a separate connection for another owner or organization.
   For **self-hosted GitLab, Gitea or Forgejo**, select **All connections → Other Git server**. Enter the installation URL including any prefix, such as `https://git.example.org/code/`, and select the provider. Listing GitLab projects requires a personal token with `read_api` and `read_repository`. A [single-project deploy token](https://docs.gitlab.com/user/project/deploy_tokens/#gitlab-public-api) cannot list projects. With that token, paste the repository URL in the wizard.
3. For **one repository**, paste its URL and select **This repository only · SSH key**. You can start with HTTPS. Follow the wizard link, paste the public key under Deploy keys and leave **Allow write access** off. Return to Arivo and verify access. For multiple nodes, save every displayed key. For self-hosted Git on a custom port, use `ssh://git@server:2222/group/project.git`. Authenticate your SSH server with its public host key verified by the administrator. Arivo knows the [published key](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/githubs-ssh-key-fingerprints) for GitHub.com on the standard port.
   If SSH is unavailable, choose **Add token** with an HTTPS URL. Select GitHub, GitLab, Gitea, Forgejo or plain Git. For a self-hosted instance with a prefix, enter the base URL in advanced settings. Add the public CA certificate in PEM format if necessary.
4. Choose **Branches and tags** or specify a full commit in Advanced mode. For automatic deployment, select a branch and save access. Configure the webhook separately.
5. For images, open **Private images and version checks**. Choose a registry and supply a username and token with pull permission. Compose services appear after preview. Dockerfile detection shows explicit base images. If FROM uses variables, choose the registry manually. Arivo never automatically shares Git access with a registry. For GitLab, you can explicitly allow reuse of the same Deploy Token if it has `read_registry`.

A one-time connection stays available on the selected servers until the first launch attempt or 15 minutes, whichever comes first. It cannot support subsequent background checks. **Save access for this project** limits access to this project. To reuse a connection on a server, open **Integrations → Git and registries → Connections**. Replace the token or revoke access there too. Listing private projects requires read permission for the provider API. With a clone-only key, paste the URL manually.

The executor stores access details on the selected VPS in owner-only files. Protect backups of `/var/lib/arivo-executor`. Revoking access in Arivo leaves the token or public key valid at the provider until you remove it there. Remote VPSs require agent 0.4.0 or later for these features.

<a id="проверить-доступ-и-заменить-подключение"></a>

### Verify access and replace a connection

Choose **Check access** after selecting a branch, tag or commit. Arivo verifies read access to that revision on each selected node. If the servers return different commits, reconcile them before launch. The selected server and repository URL survive a visit to the provider. Recheck access after changing targets.

1. Under **Integrations → Git and registries**, select **Where it’s used and how to replace it**. The list includes stopped instances, associated automatic deployment rules and update checks. Arivo matches connection IDs. Connections with identical names may have different IDs.
2. Select servers that should receive the new access. If a node fails to respond, its assignments are unknown. Restore connectivity and check again before revoking old access.
3. Enter a new token or add each new public SSH key to the provider as read-only. Keep previous access active for now. Verification covers saved assignments on selected servers. For a registry without assignments, specify an image to check. Review a changed Dockerfile in launch settings first.
4. Verify that every selected assignment is confirmed. Select **Confirm replacement** within 15 minutes and before access expires. After rejection, cancellation or an assignment change, check again. Each server switches separately. If a response goes missing, verify that server’s state before retrying.

Removing a connection in the panel leaves the key active at the provider. Delete the old token or public key there after checking all servers, including disconnected ones. For assignment checks, launch plans and state reconciliation, update both agent and executor to match the panel.

<a id="определение-по-git"></a>

## Detect settings from Git

Check the displayed commit in the initial launch plan. If a new commit arrives before confirmation, open the preview again. Changing a branch or URL requires the same check. This applies to Dockerfile, Compose and direct systemd launches even if the launch file is unchanged.

Use [launch presets](project-templates.md) for your own code. A bot that polls an API can run without a domain, HTTPS or an incoming port. For a webhook, the wizard shows the required address.

Paste the HTTPS repository URL and select **Detect from files**. The panel searches the selected directory for a Dockerfile, build files and Compose variants. Avoid deploying overrides without their own images or configurations using `env_file` separately. Detection runs no repository code.

For Compose, Arivo suggests a primary service and internal TCP port. Select the service yourself if ambiguous. **Edit** opens the other options. Enter a domain to serve a website over HTTPS. For multiple services, verify the paths. For example, `/api api:5000` sends `/api` and `/api/…` requests to container `api` with the path intact. Other requests go to the primary service. Check DNS and preview before enabling a route. If an external proxy already occupies ports 80 and 443, copy the settings from Domains.

Simple mode shows required variables such as `${NAME:?message}` and common database and sign-in options. You can generate random passwords and secrets. Keep a copy of the password you will use to sign in to the app. For an existing database, use its current credentials. Arivo suggests only selected nonsecret values from `.env.example`. It never imports `.env`.

| Example | Check before launch |
| --- | --- |
| [Plainstats](https://github.com/enotcode/plainstats/blob/30dd7731102f3b58cf82e76e9d9f1fc78a6c03eb/compose.yaml) | `compose.yaml`, service `plainstats`, port `8080`. Set `PLAINSTATS_PASSWORD`. Data persists on the named volume mounted at `/data`. |
| [WishHub](https://github.com/Rabb1tof/wishhub/blob/56e5b8f2370200efec217fd83bff62216434ba32/docker-compose.registry.yml) | Choose `docker-compose.registry.yml` for prebuilt images. The root `docker-compose.yml` contains only PostgreSQL. Specify the domain, set `POSTGRES_PASSWORD` and `JWT_SECRET`, then verify the template values and `PUBLIC_URL`. The website uses `frontend:80`. Routes `/api`, `/hubs` and `/avatars` go to `api:5000`. PostgreSQL stays on the Docker network. |

Image architecture support depends on the publisher. Advanced mode lets you specify other image tags and extra variables.

<a id="как-открыть-приложение"></a>

## Open an app

- **[Without a proxy](proxy.md#open-an-app-without-a-proxy).** For app port `18080`, open `http://localhost:18080` on the server itself. In containers, port `80` also gets local port `18080` unless you specify another. From another device, use an SSH tunnel or the **Direct IP access** switch on the instance card. Changing the direct binding restarts a running instance without building a new version.
- **By IP through a proxy.** Enable **Allow access by IP and port** during launch. For an existing app, open **Projects → instance → Publish port**. Choose a free external port from 1024 to 65535. For example, with server address `192.168.1.20` and external port `8080`, the URL is `http://192.168.1.20:8080`. The app needs an internal HTTP port.
- **By domain.** Under **Domains**, attach a domain with configured DNS. On the instance card, add another address, change the primary address or enable redirects. Follow the [DNS and HTTPS guide](domains.md). **Open service** prefers the HTTPS domain. Other addresses remain available on the instance card. Compose path rules such as `/api` work on both addresses.
- **Server only.** Keep publishing off. For Docker and Compose, specify a separate local port on `127.0.0.1` in Advanced mode if needed. For systemd, check the interfaces the app itself listens on.

If only addresses changed, select **Save addresses**. The panel checks the external port and suggests a free one on conflict. Pressing F5 never resubmits the request. For stopped instances, access begins at the next launch.

On the first route, Arivo downloads the selected proxy and verifies its checksum. Changing or closing a proxied port keeps the app running and its domains intact. Existing instances retain their access settings after an Arivo upgrade. An internal address such as `172.19.0.2:8080` is for the proxy.

> [!WARNING]
> Publishing opens HTTP on every network interface. Anyone able to reach that IP and port can access the app. Use an HTTPS domain to transmit passwords or other secrets. With UFW active, you can separately confirm opening the port for web routes or direct systemd services. [Docker may bypass UFW](https://docs.docker.com/engine/network/packet-filtering-firewalls/#docker-and-ufw). Direct publishing does not filter cookies. Use a separate hostname or browser profile for an untrusted service. Check NAT and cloud rules with your provider.

<a id="как-остановить-или-удалить-приложение"></a>

## Stop or delete an app

Open **Projects → instance**. **Stop** preserves the configuration for later startup. After confirmation, follow the task in the panel. If the proxy restarts during a port change, Arivo checks the result automatically. Leave the existing task to finish.

To remove one address, select **Unlink** beside the domain. The domain becomes available in Arivo. Change DNS records separately at your provider.

Choose **Delete instance**, or **Delete project** for the last instance. You can also use the trash icon beside the instance in the project list. In **Services**, only Arivo apps provide this action. Check the server, instance name and addresses to release. Remote servers need agent 0.3.3 or later.

- **Keep data** preserves named Compose volumes and, for systemd, the state directory and working files. Reuse the same project and instance names, launch method and template to reconnect the volumes or state directory. Systemd working files remain in the previous release directory. Reconnect anonymous Docker volumes manually. Enter settings and passwords again.
- **Delete data too** permanently removes persistent data owned by the instance. Make a backup first. If another container uses a managed volume, Arivo stops deletion.

Both options remove the instance’s configuration, internal release copies and routes. Changes inside the container outside volumes will be lost. Sources in `/srv/arivo/sources`, user images and external services stay on the server. After removing the last Git instance, configure the webhook again for a new connection.

<a id="личные-шаблоны"></a>

## Personal templates

Select **Save as template** on the instance card, review the settings and open **Projects → Templates → Mine**. [Installing again](project-templates.md) creates an independent instance. Specify fresh variable values and connections on the selected server.

<a id="переменные-инстанса"></a>

## Instance variables

Open **Projects → instance → Variables → Edit**. Select **Edit** beside a key and enter its new value. Remove individual keys or add `KEY=value` lines. You can cancel before saving. Select **Update instance** and confirm the Compose preview if needed. Saved values stay on the server. Updates preserve other variables.

<a id="развёртывание-без-git"></a>

## Deploy without Git

Open **Projects → Deploy**, select the destination server, enter a project name and choose a source.

| What you have | What to select | What to enter |
|---|---|---|
| Packaged app from the catalog | From template | Select the app. No file on the VPS is needed. |
| Docker image | Docker image | Enter a tagged name such as `nginx:alpine`. No upload is needed. |
| Local Compose file with prebuilt images | Docker Compose → Paste or upload YAML | Paste text or choose a single `.yaml` or `.yml` file up to 256 KiB. |
| Compose on the server | Docker Compose → On server | Select a file on the VPS or enter `shop/compose.yaml` for `/srv/arivo/sources/shop/compose.yaml`. |
| Prebuilt Linux program | Program | Enter `bot/bot-linux-amd64` for `/srv/arivo/sources/bot/bot-linux-amd64`. The systemd service receives one file named `./app`. |

The installer creates `/srv/arivo/sources/` on each VPS. For server sources, create a project directory inside it and upload files with SFTP or SCP using an account with write access. Grant the service permission to read the program and traverse its directories. For multiple machines, use the same relative path on each. The file picker stays within this directory and excludes symbolic links.

For `build: .`, include the build directory too. For example, put `compose.yaml`, `Dockerfile` and the source files in `/srv/arivo/sources/shop/`, then choose **On server** and `shop/compose.yaml`. If you have only a Dockerfile, build the image first or add a Compose file with the build directory. The YAML form does not accept a source archive.

Check the main service, variables and how to reach the app. For background programs you can leave the domain and port blank. The panel ignores local `.env` files. Arivo saves entered YAML for later launches, so use variables for passwords. After editing a file, review the preview again and confirm launch.

**Review changes.** On the instance page, select **Check for updates**. For Git, compare the installed commit and current branch commit. For an image project or local Compose with prebuilt images, Arivo compares versions by tag. Installation requires confirmation. If the branch or tag changed during review, check again.

If the card shows **Release switch interrupted**, addresses remain disabled until verification. Select **Reconcile instance**. Arivo compares each container’s ownership and image with launch data. Successful verification restores the running app’s addresses. After a partial launch, use **Stop** for the remaining containers of this release and check the log. Volume data stays intact.

Reconciliation also checks ownership of local and public TCP and UDP ports across all containers. An extra published port on a background task or another service blocks the check. If replacement leaves the instance stopped, it keeps its new domains with routes off. The old names become free. You can change domains before the next start.

<a id="источник-внешнего-compose"></a>

## External Compose source

For a running project, [link without restarting](operations.md#link-external-compose). The owner starts reconciliation on the external Compose card. Update the panel and agent to 0.19 or later. The selected node needs Docker Compose and `compose-link`. A local administrator can run `sudo arivo settings --enable compose-link` if necessary. This permission grants no ability to start or stop containers. API and MCP tools cannot link projects or request reconciliation files.

**File locations.** The default root for project `shop` is `/srv/arivo/sources/shop`. If the files already live elsewhere, such as `/opt/stacks/shop`, leave them in place. The administrator can specify the absolute path to this project’s dedicated directory as the sole line in `/etc/arivo/compose-roots.d/shop`. The permission directory and file must belong to root and disallow writes by group and others. Avoid shared roots spanning multiple projects. Treat paths in labels as hints. Links, paths outside the root and special files are unsupported.

**Review order.** By default, Arivo uses the working directory and file lists from all members’ labels. Under **Specify source**, select a directory inside the permitted root and enter YAML and interpolation files one per line. Preserve the order of `-f` and `--env-file` from the original launch. If the lists came from `COMPOSE_FILE` or `COMPOSE_ENV_FILES`, verify that launch retained full paths. An explicit selection must include the complete set. With a directory but no file list, Arivo checks only standard base and override names. When several files match, the owner chooses.

Arivo checks `.env` in the launch directory if no explicit interpolation files were specified. Service `env_file` files are read separately. Specify active profiles and `--scale` values, for example `api=2`. Reconciliation happens on the server. The environment report shows only variable names and comparison results. If an image, container, network, storage name or port definition uses interpolation, verify the expanded value on the node. “Internal” beside a port identifies an image or container port. A host mapping shows its published address. Resolve missing values before proceeding. For stdin imports, external workstations, unavailable shell variables or moved sources, specify a verifiable copy on the node itself.

**Git.** Supply the local working tree directory containing `.git` and the full 40-character commit ID. The server needs Git to read packed objects. Arivo verifies the current revision and the exact bytes of selected YAML files in it. Environment settings stay separate local inputs. Reconciliation neither clones repositories nor switches branches. Changes to HEAD or local files require a new check.

**Limits.** Arivo supports files up to 256 KiB, up to 16 YAML and 16 interpolation files, and up to 64 containers. The complete read including Git metadata is limited to 2 MiB. Host directories must be inside the permitted root and volumes need verified local storage. Unsupported versions, external include or extends, builds, unverified storage, unavailable revisions and mismatches with the running inventory block linking. Instances already managed by Arivo cannot be linked as external.

**Scope of the comparison.** For project networks, Arivo checks the network ID, Compose ownership, isolation (`internal`), `attachable`, and the declared driver, labels and address pool settings (`ipam`). A mismatch blocks linking. For an `external` network, Arivo verifies the reference by name and ID. Check that network’s settings separately with its owner. Before any future deployment, also compare health checks, resource limits, logging and security options on the host. A successful link does not verify those service settings.

**First edit.** Select **Compare and prepare draft** on the card. Choose a service and propose an image or replica count. In the separate plan, check affected IDs, commands without arguments, addresses, networks and mounted data. At this stage Arivo saves a proposal and lets you cancel application. The original owner retains responsibility for publishing. Prepare a backup, downtime window, health check and a fresh review of connections after the change. Avoid running external delivery and a second deployment automation concurrently.

<a id="ротация-логов-docker-и-compose"></a>

## Docker and Compose log rotation

Open **Services → Containers**, find the app by project name, choose a container and select **Log retention**. For an Arivo instance you can also use its **Log** card or **All logs**. If Compose contains several containers, select the intended one. The panel checks the driver and configured limits directly in Docker. File size multiplied by file count estimates storage per container. Actual disk use can differ.

- **Arivo container.** Open **Configure rotation**. When creating a project, switch to **Advanced → Resources and launch → Docker log retention**. Choose 1–1,024 MiB per file and 1–100 files. Arivo defaults to the `json-file` driver and three 10 MiB files per container.
- **Compose.** Explicit `logging` settings for each service take priority. Arivo adds only missing limits. Supported drivers are `json-file` and `local` with `max-size` (from `1k` to `1g`), `max-file` and `compress`. Compression with `json-file` requires at least two files. For other drivers or options, use an external project.
- **External container.** The owner sets new limits in the original Compose file or with `--log-opt` when creating the container. The `journald` driver uses system journal settings. Cleaning that journal affects all services on the node.

Checking limits is read-only. Docker removes old files during rotation. Arivo never truncates files open in the engine. To change limits on an existing instance, review settings and confirm a redeployment. Containers will be recreated and downtime is possible. Download important logs first and verify volumes and backups. Data in the container layer may be lost.

Changing only log limits preserves restart policy. **Default for launch method** keeps Docker on `unless-stopped` and preserves the Compose file settings for each service. Review restart changes in the comparison before launch. If policy depends on Compose variables, the comparison flags the affected service and hides the values.

Example of explicit Compose service settings

```yaml
services:
  web:
    image: nginx:alpine
    logging:
      driver: local
      options:
        max-size: "20m"
        max-file: "5"
```

**API and MCP.** Read with `node_docker_logs` or `POST /api/v1/control/nodes/{node}/docker-logs` using `id` from `services`, such as `docker:frontend`. The response includes `driver`, `size_bytes`, `files`, `source`, `instance` and `id`. An unknown limit returns `null`. Viewing requires read access to the services area for the entire node plus local log permission. Existing keys do not gain this permission automatically. For `preview` and `deploy` launch settings, supply `"log_rotation": {"size_mib": 20, "files": 5}` inside `config`. To edit, pass the current `config_version` as `expected_config`. Update agents to `0.18.0-rc.2` or later before transferring custom rotation settings.

<a id="сравнить-условия-запуска"></a>

## Compare launch settings

On the instance card, select **Check for updates** or open settings and preview. Verify the commit, affected services and possible downtime. The “Now” and “After” rows show only differences. Review image, addresses, startup conditions and volumes separately. For variables, you see names and change types. Command arguments stay hidden. Closing the comparison starts no deployment.

A volume change, mount point change or unverified storage layout stops launch before container replacement. Also check for undeclared volumes the image may have created. Moving data requires a separate plan and a [verified backup](backups.md). Rolling back the app cannot reverse a database migration.

Reopen the plan after changes to sources, version, container ID or volume layout. Correct settings in the saved draft. Recalculate the plan after an agent restart too. For older clients without a plan and automatic Git launches, the executor checks existing containers and volumes both before preparation and before switching.

<a id="обновление-из-git"></a>

## Update from Git

For a prepared branch, commit or image, open **Instance → Dependencies → Update app**. Review versions and dependency changes in the [update plan](diagnostics.md) before launching.

Each instance has independent settings. For example, you can run three environments of one project as follows.

| Instance | Source | Launch method |
| --- | --- | --- |
| `prod` | `main` · `compose.yaml` | Docker Compose |
| `test` | `dev` · `Dockerfile` | Docker |
| `nightly` | Prebuilt executable | systemd |

**Once.** On the target instance page, select **Update from Git**. Arivo takes the latest commit from its branch and preserves launch settings, addresses and variables.

**On every push.** Open **Automatic deployment → Update selected instances only**. Select the instance, save the rule and add a push webhook to the repository. The secret appears once. The Git server needs access to the webhook URL. Arivo updates only selected running instances matching the repository and branch.

For Compose from Git, changing a README or other nonconfiguration file preserves installed images of prebuilt services. Arivo compares each service’s image reference after variable substitution and its pull policy. An explicit `pull_policy: always` still applies. Services with `build` build from the new commit. If Compose, Dockerfile or `.dockerignore` exclusions changed, review and confirm the launch manually.

When updating a single Compose service, Arivo keeps other services pinned to registry manifests if their source, selected reference, pull policy and actual image remain the same. A previous shared local tag for that image will not be suggested on the next check.

Arivo saves each accepted event before running the job. HTTP 202 means it is queued. See the instance history and event log for results. Closing the connection does not cancel the job. After restart, the node compares saved jobs with current rules and skips instances already running the intended commit. If the branch moved, an older event cannot deploy the newer commit in its place.

**New instances for branches.** Select a project rule for particular branches or all branches, enable **Create instances for new branches** and set a limit. Child instances inherit neither secrets nor the published port of the primary instance. The project rule can also update previously auto-created instances. Automatic deployment defaults to off.

> [!IMPORTANT]
> Deploy trusted code. Arivo supports a limited set of Compose options. Privileged containers, arbitrary host mounts and external networks require manual configuration. App rollback preserves volume contents and does not undo database migrations.

[← All guides](README.md) · [Home](../README.md)
