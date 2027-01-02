<a id="прокси-и-прямой-доступ-к-приложениям"></a>

# Proxies and direct app access

<!-- arivo-languages -->
**English** · [Русский](proxy.ru.md)
<!-- /arivo-languages -->

Select a server and open **Network → Proxy**. The setting affects that node. For example, one server can run the panel and a blog with Caddy, while a second uses Traefik for websites and a separate TLS service.

| Mode | When to choose it |
| --- | --- |
| **Caddy** | Default for websites and APIs with automatic HTTPS. |
| **Traefik** | Websites, [server routes](#traefik-routes-on-one-server), dedicated TCP and UDP ports, SNI passthrough and [a website with 3x-ui on one domain](#one-domain-for-3x-ui-and-a-website). |
| **No proxy** (`none`) | Background tasks, local apps or direct IP and port access. Arivo disables domains, path routes and SNI rules. |

If your own Nginx, Caddy or Traefik already listens on 80 or 443, see [connect an existing proxy](domains.md#existing-proxy).

<a id="версия-прокси"></a>

## Proxy version

**Network → Proxy** shows the version of the binary on the selected node. The panel shows both versions if it differs from the one for new installations. `arivo update` updates Arivo while keeping the installed proxy. OS package updates also leave the Go libraries embedded in these binaries unchanged.

Before publishing a site, check advisories for the exact proxy build and plan how to restore a working configuration. Use an [external proxy](domains.md#existing-proxy) for your own update process. Avoid replacing managed service files manually.

<a id="установка"></a>

## Installation

In a terminal, run the verified installer from the [Arivo guide](../README.md). On the first interactive panel installation, choose the panel launch method, then how to publish apps. At the **Proxy** prompt, press Enter for Caddy, enter `2` for Traefik or `3` to run without a proxy.

For unattended installation with local panel access, choose one of the following commands. The last line is for a separate agent server.

```sh
sh install.sh panel --native --proxy caddy --local
sh install.sh panel --native --proxy traefik --local
sh install.sh panel --native --proxy none --local
sh install.sh agent --proxy traefik
```

For a containerized panel replace `--native` with `--docker`. When installing from a binary, use a command such as `sudo arivo install --native --proxy traefik --local`. A fresh unattended installation without `--proxy` selects Caddy. Updates and reinstalls preserve each node’s choice. Existing managed installations stay on Caddy. Use the panel to change mode.

**Configure the panel address separately.** With `--local`, use localhost on the server or an SSH tunnel. Without a proxy you can explicitly select an interface’s IPv4 address in place of `--local`, for example `sh install.sh panel --native --proxy none --http-ip 192.168.1.20`. If the installer offers HTTP by IP, the default is to decline. Accepting preserves local sign-in.

> HTTP by IP sends the owner code, password and session unencrypted. Use SSH on untrusted networks. Check the local port in the installer output or under **Settings → Addresses**.

If the local panel port is 8731, run the command on your computer and open `http://localhost:8731/`. Substitute the username and server name.

```sh
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:8731:127.0.0.1:8731 admin@server.example.org
```

<a id="как-открыть-приложение-без-прокси"></a>

## Open an app without a proxy

Set the app port during deployment. Arivo defaults to localhost on the server. For port 18080, run `curl -i http://localhost:18080/` **on the server**. To reach the same address from your computer, use an SSH tunnel and replace both occurrences of 8731 in the example above with 18080.

| Launch method | Settings | Local address on the server |
| --- | --- | --- |
| systemd | `port=18080` | `127.0.0.1:18080` if the service uses `HOST` and `PORT` |
| Docker or primary Compose service | `port=18080`, `bind=0` | `127.0.0.1:18080` |
| Docker or primary Compose service | `port=80`, `bind=0` | `127.0.0.1:18080` |
| Docker or primary Compose service | `port=80`, `bind=19001` | `127.0.0.1:19001` |

For containers, **Advanced → Local server port** (`bind`) takes priority. Without it, Arivo adds 18000 to ports 1–1023 and uses the container port number for others. `port=0` disables automatic binding. The app inside the container needs to accept connections on its container network address. Arivo settings replace mappings in the source Compose file.

Stopping an instance closes its socket and keeps its port reserved in Arivo. On conflict, edit the binding or release the port in the previous instance settings. For example, container port 80 and service port 18080 may compete for the same address.

[Docker versions before 28.0.0](https://docs.docker.com/engine/network/port-publishing/#publishing-ports) may allow a neighboring machine on the same network segment to reach a locally published port. Check your Docker version and test access from another device.

<a id="прямой-доступ-по-ip"></a>

### Direct IP access

> **A direct port is available on all IPv4 interfaces.** Traffic goes straight to the app, bypassing managed proxy HTTPS and filters. HTTP transmits data in clear text. [Docker may bypass inbound UFW rules](https://docs.docker.com/engine/network/packet-filtering-firewalls/#docker-and-ufw). Check external reachability and provider rules.
>
> [Browsers do not isolate cookies by port](https://www.rfc-editor.org/rfc/rfc6265.html#section-8.5). Each new Arivo tab has a separate API path. This prevents accidental cookie transmission to a neighboring service’s usual `/api/v1/` path. An app using a matching path could still receive the cookie. Sign-in also requires a separate tab token. For an untrusted app, use another hostname or browser profile. This matters even with two SSH tunnels to localhost.

1. In the editor, enable **Allow access by IP and port**, or select **Direct IP access** on the instance card. Changing the card setting restarts a running instance without rebuilding it. Existing connections may drop.
2. Enter a free external port of 1024 or higher. For systemd, the external and local ports must match. Arivo changes `HOST` from `127.0.0.1` to `0.0.0.0` while keeping `PORT`. If a service ignores `HOST` and listens on all interfaces in local mode, Arivo rejects the launch. Check its startup command.
3. Test access from the intended network. To disable public access, turn off **Direct IP access** and verify that the app still responds on its local port.

For Docker and Compose, changing the external port preserves the local address. For example, a container with `port=18080` and `bind=0` gets the following bindings.

| Access settings | Where the app responds |
| --- | --- |
| Local only, `publish=0` | `127.0.0.1:18080` |
| Public port 18080 matches the local port | One binding on `0.0.0.0:18080` also accepts requests through localhost |
| External port changed to 19001 | Both `127.0.0.1:18080` and `0.0.0.0:19001`. Port 18080 is closed on the network IP. |
| Direct access disabled | `127.0.0.1:18080` remains. Port 19001 is closed. |

The same principle applies to a local port set through `bind`. Direct publication through the API requires `publish` with the external port number and `direct_public: true`. To disable it, pass `publish: 0`.

**Firewall access.** For a running systemd service on a public IPv4 address, Arivo may offer to open the TCP port in UFW. Check the address and sources, then confirm or skip. Select **Check ports** to revisit this step. For Docker and Compose, open **Network → Ports** and [check bindings and rules](ports.md). Verify provider restrictions separately.

<a id="сайты-через-caddy-и-traefik"></a>

## Websites with Caddy and Traefik

Both engines support [panel and app domains](domains.md), aliases, Compose routes, WebSocket, streaming responses and [local .test names](domains.md#test-locally-without-public-dns). A website needs only an internal HTTP port. To add IP access, select **Publish port** and choose an external port different from the occupied local one. For example, `http://192.168.1.20:18080` can route to a service on port 8080.

The proxy serves this additional port over unencrypted HTTP. On both this port and HTTPS domains, both engines strip Arivo session cookies (`arivo_…`) from requests to apps and forward the apps’ own cookies.

**Network → Proxy** shows mode, status and installed version. **Check** refreshes the status. **Starts on first publication** is normal on a new node. Arivo downloads the chosen engine on demand and verifies its checksum. When no active managed routes remain, the service stops. Active Traefik TCP rules also count as routes.

Traefik reads rules from Arivo files without Docker socket access. Changing a domain, path or container IP usually requires no process restart. Adding or removing a listening port may restart Traefik. Internal components need local TCP ports 28731 and 28732. Keep them private.

<a id="домен-для-сторонней-службы"></a>

### Give a third-party service a domain

For managed Traefik, [authorize one port](#authorize-an-external-port) to route traffic without giving Arivo control of the service. The existing **Domains → Routes** workflow below is also available on Caddy and requires broader rights.

1. On the same server, open **Services → Service settings**. Choose **Resource access → Management** for the service or container. This permission also allows starting and stopping the service.
2. Select **Domains → Routes → External service**. Enter the fully qualified name, running service and internal HTTP port. Save the route and check HTTPS from a client device.

For systemd, the main service process itself must listen on `127.0.0.1` at the specified port. For a third-party Compose container, declare the port with `expose` or `EXPOSE`, for example `8090/tcp`. The container needs its own private IPv4 address and an isolated network. Public mappings of that port, privileged containers and `host` networking are unsupported. You cannot select an arbitrary URL, another server’s IP or a reserved service port.

Revoking management disables the route. After granting access, check and enable it manually. If an external tool recreated the container under the same name, verify it again and renew the grant.

<a id="сайты-и-tcp-на-одном-порту-443"></a>

### Share port 443 between websites and TCP

For Docker or Compose, choose an internal TCP port from a [local binding](ports.md). Arivo finds the current primary container address and forwards the connection there. The list excludes additional public ports and UDP. Among built-in templates, 3x-ui supports additional destinations. Select a TLS client port such as 9443. Port 2053 serves its web interface.

On a server with Traefik, open **Domains → Routes → TCP by SNI**. With Caddy the button offers to open proxy selection. Switching requires a separate action.

1. Keep a name such as `app.example.org` for the website. Give the separate service an exact name such as `stream.example.org`. It must differ from names used by the panel, websites, aliases or other enabled rules. Wildcards are unsupported.
2. Choose a running instance with its internal port or an authorized third-party service. For example, let it accept TLS on 9443. Keep 9443 closed externally and save the enabled route.
3. Connect the client to the server IP on TCP 443 and specify SNI `stream.example.org`. The connection address and name in the TLS handshake can differ. Check the client response and verify the ordinary website too.

Traefik passes the entire matching connection through. The destination service terminates TLS and handles certificates or client verification. Arivo issues no certificate for a name used only in this rule. The service logs the proxy as the source. Normal HTTPS routes serve other names. UDP 443 stays available for HTTP/3. Two destinations with identical SNI, address and port are indistinguishable.

The card shows **Enabled**, **Disabled** or **Target unavailable**. **Check** tests connectivity to the internal port. Use a real client to verify SNI and the protocol. Disabling a route frees its name for a website. Once reused, the name blocks reenabling the rule. Removing the rule preserves the service and its data.

<a id="маршруты-traefik-на-сервере"></a>

## Traefik routes on one server

Select the server under **Network → Proxy → Traefik routes**. This editor covers traffic handled by Arivo’s Traefik on that server. It works with the Dashboard off. Update the panel first, then the agent and executor on that server for 0.20 features. Older agents keep the previous controls and routes. An upgrade leaves existing permissions unchanged.

- The owner can manage routes. To delegate viewing, allow `node.proxy` for the whole server. This includes the enabled Dashboard. Project access alone is insufficient. A member can open **Proxy** from their overview.
- In the **same assignment** allow `node.route-save` to create, edit, disable or enable custom rules, and `node.route-delete` to remove them. Each operation requires **Allow**. Requests for approval and separate assignments cannot be combined. Editors can send traffic to eligible applications and authorized ports across that server.
- Only an owner can grant or revoke access to an external port, toggle the Dashboard or manage its domain. The local administrator must enable `network` for changes and additionally `route-targets` for granting and using external ports. See [server permissions](server-permissions.md#change-permissions-after-installation). On the selected server, check the current settings and enable only the required capabilities.

```sh
sudo arivo settings --show
sudo arivo settings --enable network
# Only if routing to external services is needed
sudo arivo settings --enable route-targets
```

Open **Listening addresses and ports** and search by domain, path, port or destination. Each rule shows the match, TLS handling, destination and source. **Open source settings** leads to the panel domain, app or existing **Domains → Routes** rule. Keep system entries private. Custom rules cannot take over the panel name.

<a id="доступ-к-порту-сторонней-службы"></a>

### Authorize an external port

1. Open **External routing access → Authorize a port**. Select the running service or enter its exact identifier, protocol and internal port. The service stays under its owner’s control. You need no service management permission.
2. For systemd use a full name such as `systemd:x-ui.service` and a private TCP listener on `127.0.0.1`, port 1024 or higher. Arivo also checks child processes in the unit. For Docker or Compose use the running container name, such as `docker:reports-web-1`. Declare the TCP or UDP port with `expose` or `EXPOSE` on an isolated container network. Avoid privileged containers, shared host networking and public mappings. Management and reserved ports are excluded.
3. **Review change** and confirm. This authorizes just that service, protocol and port. Use **Add route** separately to publish it. If Arivo cannot verify the listening process or a container was replaced, check the service identity and renew the grant before routing to it.

**Revoke routing access** removes all rules using the grant, including disabled ones. Review the affected addresses first. Revocation still works with `network` enabled after disabling `route-targets`. To keep the grant, disable or delete the individual route. These actions preserve the service and its data.

<a id="выбор-правила"></a>

### Choose a rule

| Incoming traffic | What to set in **Add route** |
| --- | --- |
| HTTPS and WebSocket on one name | Choose **HTTP(S) and WebSocket**. Traefik terminates TLS. Keep the site at `/` and send `/tunnel` to an HTTP service. This matches `/tunnel` and its descendants, leaving `/tunnel2` with the site. Keep the path, strip a non-root prefix or redirect to a fixed path on this domain. |
| Separate names on TCP 443 | Keep `www.example.org` for the site. Choose **TCP with TLS passthrough by SNI** for `vpn.example.org` and its private TCP port. The destination handles TLS and certificates. A single SNI cannot select two passthrough destinations. |
| TCP without SNI or UDP | Choose a dedicated free incoming port from 1024 to 65535 for that protocol, for example 8443. Traefik forwards the stream or datagrams without TLS termination. UDP 443 is reserved for HTTP/3. Arivo leaves firewall rules unchanged. Check [port access](ports.md) separately. |

For a path use `/` or up to 128 characters with nonempty segments of letters A–Z or a–z, digits, dots, underscores or hyphens. Omit `.` and `..` segments and the trailing slash. Priority 0 is automatic. For manual priorities 1–10000, a child must outrank its parent. Duplicate paths and redirect loops are blocked. To switch `app.example.org/api`, edit that route’s destination and port, then check both `/api` and `/`.

Select a running instance by project and instance or an authorized port. For Docker and Compose, additional client ports must have a private binding for the matching protocol. Keep TCP 28731–28732, the private relay range 29000–30999 and HTTPS targets 31000–31999 closed to the public.

<a id="один-домен-для-3x-ui-и-сайта"></a>

### One domain for 3x-ui and a website

Point `site.example.org` at this server and prepare a running Arivo website with an internal HTTP port. Check [DNS and certificate requirements](domains.md). Use a free name or the website’s own primary name. One public rule passes TCP 443 for this SNI to Xray. Xray accepts VLESS REALITY clients and forwards ordinary browsers to a private HTTPS entry for the same name. Arivo manages its certificate and renewal, verifies TLS 1.3 and HTTP/2 and checks the entry from the 3x-ui container network for a template installation.

- **3x-ui installed separately with systemd.** The owner first authorizes the listening Xray client port, for example TCP 9443 in `systemd:x-ui.service`. Under **Add route → 3x-ui · REALITY and website**, choose this authorized port and the website instance. This mode requires a verified Xray process in the unit. A generic external Docker grant does not provide a REALITY target.
- **3x-ui installed from the Arivo template.** Leave its client port private, for example TCP 9443. Open the instance card and choose **Application access → Configure REALITY and website**. Select the internal client port and the website by project and instance. The template supplies the port declaration, so the inbound can be configured afterward. Keep the administration interface on 2053 private.

Enter the domain, review the private HTTPS target and confirm. Copy the confirmed `host:port` into **target** in 3x-ui for this SNI. Use the displayed loopback address for systemd or the private Docker bridge address for the template. **Never send target back to public TCP 443.** Set up VLESS REALITY and its users in 3x-ui. Arivo needs no 3x-ui credentials.

Check the site and certificate in a browser and connect a real client using the same name and TCP 443. To change websites, edit the existing rule and select the other running instance. The target stays the same across this change and container IP changes. Recheck both connections. Disabling the rule restores the previously configured website route if it still exists.

<a id="просмотр-traefik-dashboard"></a>

### View Traefik Dashboard

At first interactive installation with Traefik, press Enter to leave the Dashboard off. The choice is saved per server across upgrades. The owner can change it later under **Network → Proxy**. A running Traefik restarts and connections may drop. An idle proxy waits for a route.

Select **Open Traefik Dashboard**. The official interface opens on a separate page, without the Arivo navigation. You can inspect active routers, services, middleware and configuration errors. The interface runs in an isolated frame with filtered, read-only data. Arivo checks the session and access to the selected server on every request. The control port stays private. API keys and MCP cannot open the Dashboard.

With a verified public panel domain, copy the direct link, for example `https://panel.example.org/traefik.html#local`. For a remote server use its own link with the agent ID. Existing bookmarks such as `https://panel.example.org/#traefik-dashboard/local` still work. The current tab can use its existing session. A new tab without a session takes you to Arivo sign-in and returns you to the requested server.

To use a dedicated name such as `https://dashboard.example.org/`, the owner selects **Add Dashboard domain** on the panel server with managed Traefik. Confirm an unused name you control that points to this server. Opening it drops the incoming path and query, checks access on the verified primary panel domain and returns you to the dedicated name. Sign in only at the panel address. The browser exchanges a one-time approval without putting credentials in a link. The dedicated page needs cookies and checks its parent session. After 30 minutes reopen the link to renew access.

Signing out or losing proxy permission ends access. Changing or removing the primary panel domain disables the binding. Check the new verified address before enabling it again. Switching off Dashboard closes its API and suspends the domain. Saved routes remain editable.

After upgrading from a redirect-only version, open **Network → Proxy** and refresh the routes. Arivo can update a recognized active binding without restarting Traefik. Background checks retry automatically. If the warning persists, verify the primary domain and the saved Dashboard address. Keep using the panel link until the dedicated address works.

Before rolling back, check `sudo arivo update status`. Resolve pending route changes first. With Traefik running, the owner can disable and re-enable the Dashboard rule after reviewing the change. **Changing or deleting a rule can start a stopped proxy** and bring all remaining enabled sites online. Check the addresses in the plan. If Traefik must stay stopped, leave the rules in place and postpone rollback.

<a id="проверка-и-восстановление-маршрутов"></a>

### Review and recover routes

Keep local panel access, a copy of the current rule settings and a protected backup of the server configuration and panel database. [App backups](backups.md) cover application data separately. Select **Review change**, check the server, affected addresses and any restart, then confirm once. Resolve conflicts or refresh an expired plan before applying. Arivo validates the candidate configuration and checks the applied state. After a failure, check the panel and existing routes before another change.

If disconnected, use **Check request status** in the same tab. After reloading, compare the current routes and original request ID before deciding on another action. Recheck access to the panel, website and other services. For manual recovery, edit the route back to its saved settings. A revoked grant and its rules need separate recreation.

Before [rolling the Arivo binary back](release-channels.md) to a version before 0.20, check `sudo arivo update status`. Saved custom rules, even disabled ones, external grants, an enabled Dashboard or the `route-targets` permission block rollback. Keep the current version if these settings are needed. Do not edit generated files to bypass the check.

<a id="смена-режима"></a>

## Switch modes

A remote node needs agent 0.3.0 or later with management allowed. Monitoring mode provides read-only settings. Change the panel’s own domain on the primary server.

Before leaving Traefik, disable active custom rules and revoke external port grants. Revocation removes their dependent rules, so record the settings first. Disable the Dashboard before switching if you want to keep it off when returning to Traefik.

1. Keep local sign-in or an SSH tunnel working. In **Network → Proxy**, check the node name and select a new mode. Review the current and target modes, addresses, local certificate details and any blockers in the plan.
2. Resolve listed conflicts. Disable TCP rules before moving from Traefik back to Caddy. They remain paused. When switching back, manually enable the ones you need. Arivo rechecks names and destinations. To switch to `none`, detach addresses and close proxied ports even on stopped instances. Before leaving `none`, disable **Direct IP access** on every instance, including stopped ones. Local bindings can stay.
3. Select **I understand the effects of switching** and press **Switch** once. Arivo tests the new engine on isolated ports, verifies current websites and backs up the settings. Port handover may briefly interrupt service and drop long-lived connections. The tab reconnects and displays the result automatically. No refresh is needed. Projects stay intact.
4. During the countdown, open the panel, site, alias and API in a new tab. Check certificates with your usual client. Select **Everything works, save** or **Restore previous mode**. Arivo blocks route changes, deployments and [UFW rule](ports.md) changes on this node during verification. Retry a rejected action after verification finishes.

Switching to `none` leaves existing container bindings unchanged. If an instance card shows **Internal Docker network**, choose **Bind to localhost**. Running apps need a restart for this change.

<a id="если-переход-не-удался"></a>

## If switching fails

- **The plan changed.** Refresh the page, verify the selected server and reopen the plan. Switching a running proxy requires at least 512 MiB of free space.
- **Ports are occupied.** Identify the owner under **Network → Ports → Listening**. Keep unrelated services running. For an external proxy, use [manual setup](domains.md#existing-proxy). While an address is marked external, Arivo will not move it to a different engine automatically.
- **The browser warns about the certificate.** Never enter a password or bypass the warning. Wait for switching to finish, then open the HTTPS domain in a new tab. If the warning persists, check the certificate name and issuer, A and AAAA records, port 443 and trust in the previous root for `.test`. For a site serving plain HTTP inside the container, the proxy provides the certificate. With SNI passthrough the service supplies it. The additional HTTP port by IP stays unencrypted.
- **Website check failed.** Check app availability. Preserve both engines’ storage. Keep active keys intact instead of restoring old copies over them.
- **Connection lost.** Without confirmation, the node starts rollback 150 seconds after application began. If it reboots earlier, recovery starts at boot. Return to the previous address and check **Network → Proxy → Last network change**.

If access is still unavailable, connect to the selected server over SSH or the provider console. Check services and recent messages.

```sh
sudo ss -ltnup
sudo journalctl -u 'arivo-network-*.service' -u arivo-caddy.service -u arivo-traefik.service -u arivo-bridge.service -n 80 --no-pager
```

If a network operation is incomplete and you need to **cancel** it, run `sudo systemctl start arivo-network-recover.service`. The same service restores previous rules for an incomplete UFW operation. Verify you are cancelling the intended change. Then check access again. Keep the pending operation directory and avoid running two proxies on the same ports.

[Lab checks](proxy-testing.md) · [Certificate migration and renewal test](proxy-acme.md)
