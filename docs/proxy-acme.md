<a id="проверка-продления-и-переноса-сертификата-через-pebble"></a>

# Test certificate renewal and transfer with Pebble

<!-- arivo-languages -->
**English** · [Русский](proxy-acme.ru.md)
<!-- /arivo-languages -->

The [Pebble scenario](../tests/lab_proxy_acme.py) tests certificate issuance, transfer and renewal in an isolated VM. The site uses the reserved `.example` zone. Arivo’s separate local authority serves `.test` domains, which makes them unsuitable for this test.

| Mode | Checks | Pebble orders |
| --- | --- | --- |
| Default | Traefik → Caddy → Traefik, IP validation on both engines, renewal by Traefik’s built-in client | 2 domain and 2 IP orders |
| `ARIVO_LAB_TRANSFER_RENEW=yes` | Traefik → Caddy, CA outage and renewal of the transferred certificate through Arivo | 2 domain orders, no IP orders |

<a id="среда"></a>

## Environment

Use a disposable amd64 Linux VM named `arivo-lab-*` with address `192.0.2.7` and no IPv4 or IPv6 default routes. Run as a regular user with `sudo -n`. Install the Arivo panel version in [Cargo.toml](../Cargo.toml) with `--native --local --proxy traefik`. Start with a clean installation without projects, routes, installed proxies or old proxy storage. Local sign-in must work on `127.0.0.1:8731`.

Keep TCP 80, TCP and UDP 443 and local TCP ports 28731 and 28732 free. Allow traffic on loopback. Keep these ports closed to external networks. The VM must have no active `arivo-cert.service` or `/run/arivo-challenges` directory. The test leaves UFW, system DNS, hosts, clocks and the system trust store unchanged.

Prepare the standard lab tools, including Python 3, OpenSSL, systemd and iproute2. Put three previously downloaded official Linux amd64 archives in the home directory. The scenario verifies each file’s SHA-256 before use.

| File | Contents |
| --- | --- |
| `pebble.tar.gz` | Pebble 2.10.3, the same archive used by `tests/acme.sh` |
| `traefik.tar.gz` | Traefik 3.8.3 |
| `caddy.tar.gz` | Caddy 2.11.9 |

<a id="запуск"></a>

## Run the test

Run from the root of the Arivo revision under test inside the guest. Use a fresh VM snapshot for each mode.

```bash
ARIVO_LAB_VM=yes ARIVO_PROXY_CACHE="$HOME" PEBBLE_ARCHIVE="$HOME/pebble.tar.gz" \
  python3 -B -u tests/lab_proxy_acme.py
```

Choose the second mode to test renewal of a transferred certificate separately.

```bash
ARIVO_LAB_VM=yes ARIVO_LAB_TRANSFER_RENEW=yes ARIVO_PROXY_CACHE="$HOME" \
  PEBBLE_ARCHIVE="$HOME/pebble.tar.gz" python3 -B -u tests/lab_proxy_acme.py
```

The scenario activates a test owner through `lab_services.connect()` and publishes one systemd app. It starts a local Pebble and a dedicated DNS server that resolves the app hostname to `127.0.0.1`. Only Pebble uses that server through `-dnsserver`. All client checks use loopback with real SNI, hostname validation and TLS chain verification.

Within a run, Pebble profiles `default` and `shortlived` have identical lifetimes. The main mode uses 30 days plus 120 seconds and transfer mode uses 130 seconds. This keeps the renewal window independent of the CA’s profile selection. These lab lifetimes differ from actual public IP certificate lifetimes.

The temporary file `/run/systemd/system/arivo-broker@.service.d/zz-arivo-acme.conf` overrides normal lab settings with ports 80/443 and passes the following parameters to the executor.

| Variable | Purpose |
| --- | --- |
| `ARIVO_TRAEFIK_CA_SERVER` | Local ACME directory URL on a random Pebble port |
| `ARIVO_TRAEFIK_CA_CERT` | Certificate for verifying the Pebble server’s own HTTPS connection |
| `ARIVO_PROXY_CA_CERT` | Pebble root for checking the app certificate during switching |

<a id="основной-прогон-с-проверкой-ip"></a>

## Main run with IP validation

Only within the Arivo executor’s mount namespace, the scenario supplies a test `panel.env` with `https://127.0.0.1:8731` through `BindReadOnlyPaths`. This enables normal IP HTTP-01 routing when generating Traefik and Caddy configurations. The original panel file and local sign-in remain unchanged.

A separate ACME v2 test client using Python and OpenSSL places two `shortlived` orders. It accepts only the current Pebble’s local addresses. The production `arivo certificate` client uses a public CA and stays off in this lab. Test certificates are never installed in the panel.

For each order, a temporary service with `User=arivo`, `RuntimeDirectory=arivo-challenges` and directory mode `0755` receives only the public HTTP-01 response on stdin. It verifies access restrictions on internal files, publishes a temporary file with mode `0644` and makes a loopback HTTP request with `Host: 127.0.0.1`. Once Pebble validates the order, the file is removed. The service exits and systemd removes the directory. Test the standard IP client separately with `cargo test --locked cert::tests::` and `PEBBLE_ARCHIVE="$HOME/pebble.tar.gz" bash tests/acme.sh` on a build machine with Rust installed.

<a id="критерии-успеха-основного-прогона"></a>

### Acceptance criteria for the main run

1. Traefik obtains a certificate through TLS-ALPN-01. The client verifies the chain against the test root and receives the app’s HTTPS response. Pebble confirms one issuance.
2. IP validation through Traefik, then Caddy, returns the exact active file contents with status 200. Expect 404 for an unknown name and after file removal. The `arivo` user cannot access private Traefik files, the Caddy control socket or transferred key storage. The proxy retains its PID through each IP check. OpenSSL verifies the chain, IP and public key against the order.
3. The site leaf certificate’s SHA-256, serial number and validity remain identical during and after each switch. Caddy loads the transferred certificate and key pair. Switching itself creates no new orders.
4. Pebble issues the domain certificate for 30 days plus 120 seconds. The scenario waits for the standard 30-day renewal window, then restarts `arivo-traefik.service` once to trigger the built-in check. It leaves `acme.json` and the system clock untouched. It verifies revalidation, a new serial number and fingerprint, later expiry and working HTTPS. The Pebble log must show exactly four successful orders, two for the domain and two for the IP. Expect a wait of about two minutes. This check does not measure the background scheduler interval.
5. The scenario stops the test app, removes its routes, source file and temporary executor override, then stops local Pebble and DNS processes.

<a id="продление-перенесённого-сертификата-на-caddy"></a>

## Renew a transferred certificate with Caddy

For the second mode, use a clean node without an existing account in `/var/lib/arivo-executor/gateway-public`, a `/run/arivo-domain-challenges` directory or the `arivo-gateway-renew` service and timer. The scenario temporarily adds a startup condition in `/run/systemd/system/arivo-gateway-renew.service.d/zz-arivo-acme.conf` to prevent background timer renewal during the test. It removes the file afterward.

1. Traefik obtains a certificate valid for about 130 seconds from Pebble via TLS-ALPN-01. After switching to Caddy, the client establishes a fresh TLS connection and verifies the original certificate, chain and app response. Pebble still has one order.
2. Using the certificate’s actual dates, the test calculates and waits for the final quarter of its lifetime. [Pebble includes both boundary seconds](https://github.com/letsencrypt/pebble/blob/v2.10.3/ca/ca.go#L271-L279), so a value of 130 gives a 129-second difference. Expect about 98 seconds from initial issuance to verification. The system clock stays unchanged.
3. The first `arivo gateway-renew` call targets a reserved port on `127.0.0.1` with no listener. The command must report an error for the site name. Caddy continues serving the valid certificate and app response. No extra order appears.
4. The second call uses the reachable directory of the same Pebble instance. The CA log must show an [HTTP-01 request](https://github.com/letsencrypt/pebble/blob/v2.10.3/va/va.go#L692-L702) for the test name on TCP 80 served by Caddy. The client verifies the app response, new fingerprint and serial number, and later expiry.
5. A third call with the same parameters must keep the new certificate. The scenario compares IDs of [created orders](https://github.com/letsencrypt/pebble/blob/v2.10.3/wfe/wfe.go#L1693-L1707) and [orders with an issued certificate](https://github.com/letsencrypt/pebble/blob/v2.10.3/ca/ca.go#L438-L443) in the Pebble log. Expect exactly two, including the first issuance under Traefik.

6. Switching to Traefik and back must preserve the new certificate throughout. The old ACME client must create no third order. The plan checks lifetime and name without exposing keys.

The scenario passes `ARIVO_TRAEFIK_CA_SERVER`, `ARIVO_TRAEFIK_CA_CERT` with the public Pebble API certificate and ports 80/443 in `ARIVO_PROXY_HTTP_PORT` and `ARIVO_PROXY_HTTPS_PORT` to all three calls. Commands run in a `--local` installation environment without overriding `panel.env` for the CLI. Reproduce this check only through the scenario. Without test CA parameters the client may contact a public ACME service.

<a id="после-испытаний"></a>

## After testing

The lab retains the Arivo test installation, local owner, proxy services and their storage. The temporary CA address remains in configuration. Restore a clean VM snapshot for another run. Keep this installation out of production.
