<a id="домены-и-https-в-arivo"></a>

# Domains and HTTPS in Arivo

<!-- arivo-languages -->
**English** · [Русский](domains.ru.md)
<!-- /arivo-languages -->

The panel, a blog and other apps can share one IP. Point each name at the correct server in DNS, then choose the server and target in Arivo. The panel and each instance support up to 128 names apiece.

First check **Network → Proxy**. Domains work with Caddy and Traefik. **No proxy** mode supports [local ports and direct IP access](proxy.md#open-an-app-without-a-proxy).

| Target | Example address | Where to configure it |
| --- | --- | --- |
| Panel | `arivo.example.org` | Domains → Panel |
| Blog | `example.org` and `www.example.org` | Projects → blog → Configure domains |
| Another app | `app1.example.org` | Domains → Add domains |
| API on the same site | `https://app1.example.org/api` | Compose instance settings → Add API path |
| External HTTP service | `reports.example.org` | Domains → Routes → [External service](proxy.md#give-a-third-party-service-a-domain) |
| External port without service management | `reports.example.org/api` | Network → Proxy → [External routing access](proxy.md#authorize-an-external-port), managed Traefik only |
| Service with its own TLS | `stream.example.org` on TCP 443 | Domains → Routes → [TCP by SNI](proxy.md#share-port-443-between-websites-and-tcp), Traefik only |

<a id="как-работать-со-списком"></a>

## Manage the list

You can prepare a list before the first deployment. The **Panel** tab applies to the primary server. **Apps** lists instance addresses on the selected node. **Routes** contains external services and SNI rules. Search by domain or instance.

1. Select **Add domains**. Paste fully qualified names separated by newlines, spaces or commas. Enter up to 128 at once. Arivo saves each distinct name once.
2. Select **Leave unassigned** to save without publishing, or assign names to one instance immediately. For the panel, confirm each new address separately.
3. To bind a subset, select the names and choose **Assign**. **Select unassigned** respects the current search across multiple pages. Check the list in the assignment dialog. The app keeps its existing primary address.
4. To transfer a name, detach it from its current app. Assign it again from **Unassigned**. There is no route between these steps. Disabling a panel address ends sessions on that address. You cannot disable the address your current tab uses.
5. If you opened another tab before the latest edits, refresh it before saving again. Arivo preserves assignments already applied in case of conflict.

**Subdomain zones.** Under **Domains → Zones**, add names such as `example.org` and `example.net`. Alternatively, enable **Also use as subdomain zones** during import. A zone can also serve as a website address. **Default** selects a zone for future suggestions. Removing a zone from the list leaves its websites online. On first opening the list, you can still use the zone from the previous version.

Select **Subdomain**, enter `shop`, choose a zone and check the full name. With `example.net` you get `shop.example.net`. Specify a destination or save it unassigned. During deployment, choose a prepared name or a zone for automatic suggestions. Configure DNS separately. The list stores up to 2,048 names and 128 zones per server.

<a id="как-отвязать-одно-имя"></a>

### Detach a single name

Open **Domains** or the instance card. Select **Unlink** beside the address and check the destination. The app keeps running. If removing the primary address, review the new primary domain in the confirmation dialog. **Network → Proxy** can also remove an additional HTTP or SNI route.

The name returns to the list of unassigned domains. DNS records and other assignments remain. If the template stored the primary address in app settings, change it in launch settings and update the instance.

<a id="1-подготовьте-сервер"></a>

## 1. Prepare the server

- For managed HTTPS, direct incoming TCP traffic to server ports 80 and 443. Check rules at the provider, on the server and on the router if using NAT. Those ports suffice for the panel domain. Keep the internal Arivo and database ports closed to the internet.
- When 80 and 443 are free, Arivo installs the selected engine on the first active publication. Both engines redirect HTTP to HTTPS and issue and renew certificates. Public HTTPS needs working DNS, incoming CA validation requests and outbound TCP 443. HTTP/3 also needs UDP 443.
- For public domains, Traefik uses TLS-ALPN-01. Incoming TCP 443 must reach Traefik with the original TLS stream. If another proxy or CDN fronts the server, check where TLS terminates.
- If your Nginx, Caddy or Traefik already occupies either port, keep it running. Arivo shows manual configuration parameters. See [connect an existing proxy](#existing-proxy).

For a public domain on a VPS with UFW active, Arivo may offer to allow TCP 80 and 443 on the public IPv4 address from all sources. The app port has a separate prompt. You can skip the request and select **Check ports** later. Review [active rules and listeners](ports.md). Configure DNS, NAT and the provider firewall separately.

<a id="2-создайте-записи-в-dns"></a>

## 2. Create DNS records

Open DNS management at the provider hosting the `example.org` zone. Replace the sample IP with your server’s public IPv4 address.

| Type | Name in zone | Value | Purpose |
| --- | --- | --- | --- |
| A | `arivo` | `203.0.113.10` | Panel |
| A | `app1` | `203.0.113.10` | App |
| A | `@` | `203.0.113.10` | Zone apex for the blog |
| CNAME | `www` | `example.org` | Second blog name |

Some providers use a blank name at the apex. Enter names without a scheme, port or path. Choose one mapping per name. Never add a CNAME over an existing A record for the same name.

If the blog is already serving traffic, keep `@` and `www` unchanged until you [review the move](#move-a-live-blog).

- Add AAAA only for a server with working public IPv6. An old AAAA record can send visitors and [certificate validation](https://letsencrypt.org/docs/ipv6-support/) to another server.
- For many subdomains, consider [an A record named `*`](https://developers.cloudflare.com/dns/manage-dns-records/reference/wildcard-dns-records/). It directs unused names to the server too. The zone apex still needs its own record. For a few names, explicit records are easier.
- Enter each fully qualified name in Arivo. A DNS wildcard creates no route or shared certificate. Names for the panel, sites, aliases and active SNI TCP rules must be distinct. Changing case or adding a trailing dot cannot reserve a name twice.
- With a DNS proxy, you can leave new test records in DNS-only mode for initial checks if exposing the IP is acceptable. Keep existing protection for a live site.

Check the address from a client device. Use `getent ahosts arivo.example.org` on Linux or `Resolve-DnsName arivo.example.org` in PowerShell. Until the TTL expires, networks may return different answers.

<a id="сверить-запись-приложения"></a>

### Check the app’s record

In **Network → Domains and HTTPS**, select **Check DNS** beside an assigned name. Enter the zone you manage. For `shop.example.org` in zone `example.org`, copy `shop` as the record name. At the apex use `@`. Without a zone, Arivo shows the full name with a trailing dot. Copy the record value separately.

Compare the expected public address with the selected node’s system resolver response. Check the timestamp, A and AAAA. Verify every additional address, including IPv6. Behind NAT, confirm the public IP with the provider. Mark an external proxy or CDN if present. In that case the result may legitimately differ from the VPS address. Arivo uses an address you enter manually only for comparison in this tab.

**Check again** refreshes the observation. **Check HTTPS** separately verifies the certificate and HTTP response on the enabled route. For HTTP 502, open the app and check its port, status and proxy log. Matching DNS alone cannot confirm TLS. Checking and copying fields leaves provider records intact and requests no certificate reissue.

<a id="3-подключите-панель"></a>

## 3. Connect the panel

1. Sign in at a working address. Keep local access or an SSH tunnel available throughout verification.
2. Open **Domains → Panel**. Select an unassigned name or enter `arivo.example.org`, then select **Add domain**.
3. Open the dialog link. Check the name and certificate validity. Sign in as usual or use the one-time transfer code within 10 minutes. Resolve any certificate warning first.
4. At the new address, open **Domains → Panel** and select **Confirm new address**. For passkey-only access, register a passkey on the new domain before confirming.
5. Add additional domains one at a time. Old addresses remain active during verification. Select **Cancel change** to stop.

Each domain has a separate session. Confirmation preserves localhost and any previously enabled IP sign-in. Manage IP access in **Settings → Addresses** from a confirmed domain or localhost. For private networks, use the switch from localhost or run `sudo arivo lan` on the server. This command may restart the panel. Check the status with `sudo arivo lan --status`.

<a id="отдельный-сертификат-панели-на-публичный-ip"></a>

### Separate certificate for the panel’s public IP

When installing with Caddy or Traefik, you can request HTTPS for the public IP of the panel. Supply your server address with `--public-ip` and accept the CA terms. For unattended installation after accepting the terms, use `--accept-acme`. Open the issued address including the panel port. LAN sign-in and `.test` sites use separate certificates.

The `arivo-cert.service` service chooses HTTP-01 if TCP 80 is free. If occupied, it tries TLS-ALPN-01 on a free TCP 443. If a managed proxy already serves both ports and has an IP validation route, the service tests a temporary file on TCP 80 and uses HTTP-01 without stopping sites. Keep that port accessible for renewal. Check daily verification with `systemctl status arivo-cert.timer`. On error, inspect `sudo journalctl -u arivo-cert.service -n 40 --no-pager` and keep SSH access available.

<a id="если-открывается-чужой-сайт-или-не-выдаётся-сертификат"></a>

### If another site opens or certificate issuance fails

In **Domains**, select **Check HTTPS**. This runs on the server. For a public panel domain, Arivo also verifies that the response comes from the current panel instance. Browsers may use cached addresses or old connections. Verify the name and certificate before sending a password or transfer code.

1. Check A and AAAA on every authoritative DNS server for the zone. For example, run `dig +short NS example.org`, then `dig @ns1.example.org arivo.example.org A +short` and repeat for AAAA using your actual nameservers. An [explicit subdomain record](https://www.rfc-editor.org/rfc/rfc4592#section-3.3) takes priority over `*.example.org`. If nameservers return different addresses, wait for synchronization and the previous TTL to expire. Contact your DNS provider if disagreement persists.
2. Run `curl -I https://arivo.example.org/`. An HTTP redirect alone cannot confirm working HTTPS. To check a specific VPS without changing DNS, run `curl -I --resolve arivo.example.org:443:192.0.2.10 https://arivo.example.org/` with your own address and domain.
3. Select **Check ports**. Review the `arivo-caddy.service` or `arivo-traefik.service` journal on the selected server. If DNS already points to it and verification failed, select **Retry HTTPS**. Arivo checks DNS and the certificate and, if necessary, asks the active proxy to retry. Check the result in a few minutes.

Retries are available once per server every five minutes for an active managed public domain on standard ports 80 and 443. DNS must return a single IP belonging to that server. For multiple addresses, a CDN, NAT or external proxy, verify each step manually.

<a id="4-подключите-сайт-и-его-api"></a>

## 4. Connect a website and API

1. Launch the app with its internal HTTP port. A domain works without separate IP and port publication.
2. Under **Domains → Add domains**, select an instance as **Destination**. Enter the primary domain and extra names, or assign several from **Unassigned**. The instance card provides the same list.
3. Save addresses and select **Check HTTPS**. Test the site externally in a browser. HTTP 401 or 403 may indicate the app requires sign-in. For 502, check process status and the HTTP port.
4. For Compose, choose a primary service such as `frontend` on port 80, then add API paths. Each destination must be a service within this project.
5. Check the app’s own public URL, allowed hosts, CORS and OAuth callback URLs. A domain change in Arivo updates routing without a rebuild. The app itself may require variable changes or a frontend rebuild.

Given `/api api:5000` and `/api/v2 next:6000`, both engines use the longest matching path at segment boundaries. The path and query parameters are preserved.

| Request | Destination |
| --- | --- |
| `/api` or `/api/orders?limit=5` | `api:5000` |
| `/api/v2/orders` | `next:6000` |
| `/apix` | `frontend:80` |

All names serve the same site by default. To consolidate on one address, choose **Make primary** and enable **Redirect to the primary domain**. HTTPS app aliases return 307 with the original path and parameters. Each name needs a valid certificate.

On a panel alias with redirects on, GET and HEAD receive 307 and all other methods receive 405. Use the primary address for forms and API calls. Enable redirects from the primary domain. This ends sessions on other names. Disable redirection before changing the panel’s primary name.

<a id="сертификаты-при-смене-движка"></a>

### Certificates when switching engines

Caddy and Traefik use separate ACME stores. For active sites, Arivo checks certificate validity and matches the name and key. Unless the new proxy already has a valid certificate expiring at the same time or later, Arivo transfers the current pair. Arivo renews it using HTTP-01 through the active proxy. **Keep incoming TCP 80 open for transferred domains.** The site continues using the existing pair during validation. On issuance failure it remains valid until expiry and Arivo retries on schedule. The chosen proxy’s built-in ACME client handles new domains. Avoid manually transferring ACME files between engines.

In the proxy switch plan, expand **Site certificates** and review each domain, expiry and certificate source. When returning to Traefik, Arivo checks whether the other proxy replaced an older certificate with a newer one. Before startup, it removes an obsolete single-name record from renewal and keeps the original store in a private executor directory. The account and certificates for other names remain in place. Arivo blocks automatic replacement of shared multi-name certificates.

Arivo uses `arivo-gateway-renew.timer` for transferred and local certificates. Check its state with `systemctl status arivo-gateway-renew.timer`. The timer may be absent when the engine manages every certificate itself. Open primary domains and aliases from a client device before [confirming the proxy switch](proxy.md#switch-modes).

<a id="перенос-работающего-блога"></a>

## Move a live blog

1. Record the original A, AAAA, CNAME and TTL values. To reduce TTL, do so at least one original TTL before moving. Back up data and configuration.
2. Connect `preview.example.org` to the new server. Test the website, posts, links, images and sign-in. Restrict access to a test copy containing private data.
3. If posts or comments can change, synchronize the database and uploaded files before switching. Avoid concurrent writes to two different copies.
4. Prepare routes for `example.org` and `www.example.org` on the same instance. When the copy is ready, switch DNS and check both names over HTTPS. Automatic certificate issuance can take time after switching. For uninterrupted migration, prepare a certificate at the existing proxy in advance or keep a working entry point during the move.
5. Make `example.org` primary if needed. Optionally enable redirection from `www`. Remove the test name from routing and DNS after verification. Retain the old installation until the previous TTL expires and you have verified the new data.
6. To roll back, restore the previous DNS records and make sure the old installation has current data. Wait for caches to refresh.

<a id="существующий-прокси"></a>

## Existing proxy

If a third-party program already occupies TCP 80 or 443, its owner keeps control of the service and configuration. Identify the listener under **Network → Proxy**. With Caddy or Traefik selected, you can save a domain marked **External proxy**. **No proxy** disables domain binding in Arivo.

Under **Domains**, expand **External proxy · Configuration** on the app route. Use the Caddy or Nginx example or transfer the listed destinations and paths to your proxy configuration. Configure certificates, redirects and cookie protection yourself. Assign separate hostnames to apps.

For the panel, forward the original `Host` header to the address shown when adding the domain. The following example assumes Caddy is already installed on the same server and the local panel port is 8731.

```caddyfile
arivo.example.org {
    reverse_proxy 127.0.0.1:8731
}
```

In a container with its own network, `127.0.0.1` refers to that container. Check destination reachability from the proxy. If you use an app container’s IP, recheck after recreating the container. Arivo leaves your configuration intact.

If Arivo serves 80 and 443 and you need HTTPS routing to a third-party service or container, use an [external service route](proxy.md#give-a-third-party-service-a-domain).

<a id="локальная-проверка-без-публичного-dns"></a>

## Test locally without public DNS

1. Add `app.arivo.test` to a running app. Names under `.test` require neither public DNS nor public certificate issuance. Select **Check HTTPS**. This runs on the server and leaves your computer’s settings untested.
2. On the selected node, open **Network → Proxy → Download .test certificate**. Once the local CA exists, `arivo-test-ca.crt` becomes available. Verify its SHA-256 through an independent trusted channel such as SSH on this server.

If the server has `/var/lib/arivo-executor/gateway-ca/root.crt`, use that file. For an installation using the original Caddy authority, the root is at `/var/lib/arivo-caddy/.local/share/caddy/pki/authorities/local/root.crt`. Run the command on the server with the corresponding path.

```sh
sudo openssl x509 -in /var/lib/arivo-executor/gateway-ca/root.crt -noout -fingerprint -sha256
```

On the client, compare the downloaded fingerprint with the one from the server. You can ignore `:` separators. If they match, test the app using your server IP. These commands leave DNS and system trust unchanged.

```sh
openssl x509 -in arivo-test-ca.crt -noout -fingerprint -sha256
curl --cacert arivo-test-ca.crt --resolve app.arivo.test:443:192.168.1.20 https://app.arivo.test/
```

For a browser, configure local DNS or add `192.168.1.20 app.arivo.test` to the client’s hosts file. Trust **only the public root certificate** in a test profile. The authority can sign other names too. After testing, remove the temporary entry and identify the certificate by fingerprint before removing it.

Switching engines should preserve the trust root. The site certificate itself may change. If an existing client stops trusting the site, restore the previous mode and check the CA on the server. Never accept an unfamiliar root to bypass a warning.
