<a id="проверка-arivo"></a>

# Test Arivo

<!-- arivo-languages -->
**English** · [Русский](README.ru.md)
<!-- /arivo-languages -->

<a id="языки-и-совместимость"></a>

## Languages and compatibility

- [Documentation checks](language_docs.py) cover translations, same-version links, anchors, images, commands, a fourth locale and repeat generation. [Add a language](../docs/add-language.md) explains preparation, review and build. Comparing installation examples never runs the commands.

- The [inventory](../docs/localization-inventory.md) and [scanner tests](language_inventory.py) cover renderers, language-dependent decisions and source data.
- The [catalog test](language_catalogs.py) runs in a temporary directory. Copies of English strings in a test locale check structure. Real translations are checked separately. The build verifies package contents and registry version.
- [Rust tests](cases/language.rs) use [shared examples](language_samples.json) with fractions and different plural rules. The [HTTP test](http_scenarios.py) reads embedded assets before sign-in and checks MIME, gzip, CSP, version and absence of internal files.
- [Compatibility checks](recovery_code.test.mjs) distinguish legacy messages from new coded errors. They exercise notification navigation, Compose settings and warnings about automatic deletion and concurrent execution.

<a id="начальные-разрешения-панели"></a>

## Initial panel permissions

- [UI rules](access-rules.test.mjs) compare the permission list with the executor. A [Chromium scenario](basic_access.cjs) checks monitoring without control commands, separate log access, permission checks before metric refresh, server selection, monitoring-only mode and member roles. It tests keyboard and touch in both orientations.
- The [profile matrix](cases/basic_permissions.rs) covers Enter, unattended launch, agents, saved servers, explicit flags, earlier formats and disabling nested permissions. The [launch fixture](cases/lifecycle.rs) checks ID, owner, image, service command and release before log reads. [Member, HTTP and MCP checks](automation_scenarios.py) prevent approval from granting control to monitoring-only users.
- [Signed build installation](lab_bootstrap.py), [catalog app](lab_catalog.py) and [public installation](public_install.py) run in normal disposable jobs. They cover the exact initial permission set, app logs and updates, lack of system journal access, reinstall after permission restrictions and agent role.
- Run the [isolated local check](lab_basic_permissions.py) only in a dedicated disposable `arivo-lab-*` VM with `ARIVO_LAB_VM=yes` and no network adapter or default routes. Prepare Docker with test image `arivo-test:local` and restic. Install a fresh local-only panel without permission flags. As an unprivileged test user, run `python3 -B tests/lab_basic_permissions.py`. The test registers a temporary owner, creates an app, checks logs and history, changes local permissions and verifies denial of app deletion and external container control. Use a fresh VM image for each repeat.

[System actions](basic_system.cjs) check denial explanations, a busy window, disconnection and restoration of previous proxy and UFW settings after revocation. The [launch form check](basic_launch.cjs) varies the server, publication permission and Docker availability, checks a pending permission request for the second machine, draft retention and manual backup without scheduling. The [main browser suite](browser.cjs) starts with a local panel without an executor. The controlled executor simulation uses separate availability and capability data. Installed-machine permission checks run separately.

For the [additional installed browser test](lab_basic_browser.cjs), run `ARIVO_LAB_VM=yes ARIVO_LAB_BASIC_BROWSER=1 python3 -B tests/lab_basic_permissions.py` only in the guest described above. It needs `RUNNER_TEMP` for a temporary test account, local `./node`, Playwright, `browser/chrome-headless-shell` and its libraries in `lib` in the VM workspace. Chromium signs in over loopback, opens an app log and changes history recording for an external container. The test verifies the single write body, process ID and absence of control commands.

<a id="контейнеры-и-внешний-compose"></a>

## Containers and external Compose

- [Docker state tests](docker-state.test.mjs) cover phases, exact ports, exit reasons and group membership. [Controlled Chromium responses](docker_browser.cjs) and [Compose scenarios](compose_browser.cjs) cover returning to the list, late state, logs and action limits on different screens.
- [HTTP with a test executor](automation_scenarios.py) checks full IDs for log reads, independent grants, revocation and path hiding. The [installed panel](lab_external.py) compares states, IDs, networks, mounts and command results in real Docker. Run it only on a disposable VM or a normal CI installation job.

<a id="привязка-внешнего-compose"></a>

### Link external Compose

- [Bundle reads](cases/compose_bundle.rs) check order, permitted roots, link rejection, file replacement under the same name, Git before and after object packing, unknown variables and incompatible formats. [Docker inventory](cases/compose_inventory.rs) checks commands, replicas, owners, environment and ports.
- The [UI model](compose_link.cjs) uses controlled responses to exercise lost confirmation, double clicks, node changes, permission denial, volume conflicts, cancellation and unlinking. [API tests](automation_scenarios.py) use a temporary panel and SQLite. The [agent test](agent_scenarios.py) uses separate processes with mTLS and a controlled executor.
- Test the [installed panel](lab_compose_link.py) through `lab_external.py` on a disposable VM or standard runner. Verify full IDs, PIDs, startup times, ports, addresses, data, files and absence of mutation events in Docker. A separate read check uses inotify. Creation, forced replacement of one replica and deletion belong exclusively to the fixture and run outside the measured interval. Never run on a working machine.

<a id="журналы-и-квитанции"></a>

## Logs and receipts

[Log selection](source_logs.cjs) and [diagnostics](diagnostics_browser.cjs) exercise the interface with controlled responses. [HTTP scenarios](automation_scenarios.py) check bounded reads, a second session after disconnect and replay of the original request. For an installed panel, the [Compose scenario](lab_external.py) compares a completed task’s history read, active subscription and Docker events. Use only a disposable environment.

<a id="доступ-обновление-и-первый-вход"></a>

## Access, updates and first sign-in

- [Key scenarios](control_scenarios.py) and a [browser with a live API](delegation_browser.cjs) verify the diagnostics profile in HTTP and MCP, revocation, read scope and absence of commands during preview. Separate checks cover an older agent without a plan and publication changes before approval.
- [Connections](connection_usage.cjs), [launch plan](launch_impact.cjs) and [first steps and DNS](first_step_dns.cjs) use controlled responses. They reproduce offline servers, lost replies after switching, denial, stale drafts, different snapshots and DNS read failures. [dns-records.test.mjs](dns-records.test.mjs) and [source_links.test.mjs](source_links.test.mjs) also test address comparisons and link generation.
- Run [self-hosted Git and HTTPS](lab_git.py), [SSH](lab_ssh_git.py), [registry](lab_registry.py), [launch settings changes](lab_deploy.py) and [backups](lab_backup.py) only in a disposable VM or standard installation job. These use local test providers and synthetic data. They exercise real access requests, keeping previous assignments on failure, executor operation, Docker IDs and mounts and isolated restoration. Never use live tokens or projects.

<a id="серверы-и-ssh-в-018"></a>

## Servers and SSH in 0.18

- In a new disposable `arivo-lab-*` VM with loopback only, run `ARIVO_LAB_VM=yes python3 -B tests/lab_ssh_journal.py` as a regular user with `sudo -n`. You need an installed panel with `ssh-admin` and `ssh-protection`, a working `sshd -T` check, OpenSSL and systemd. The scenario targets Ubuntu 22.04 with systemd 249 and Ubuntu 24.04 or later. A dedicated test service writes synthetic OpenSSH events. A separate service with the same process name writes more than a full window of unrelated rows. The SSH limits must count only records from the expected units. A temporary panel and second agent over mTLS check recent sign-ins, user history, diagnostics and result truncation.

- `navigation_controls.cjs` and `operations_review_controls.cjs` check navigation, the agent listener action and confirmations. `browser.cjs` tests the real local UI, including panoramic layout, mobile width and request logs.
- `ssh_admin_browser.cjs`, `ssh_identity_controls.cjs` and `ssh_protection_browser.cjs` exercise browser actions with controlled responses. `ssh-keygen.test.mjs` opens a generated key with the system OpenSSH tools. HTTP tests use a separate HTTPS session and check single-use invitation presentation.
- `lab_ssh_keys.py` and `lab_ssh_terminal.py` require a disposable machine with the executor installed. A separate SSH service uses its own directory, a random port and loopback. `check_ssh_protection.sh` checks isolated Fail2ban responses without access to host network rules. Rust tests for `ssh_protection::jail` separately cover the port from `sshd -T`, `ssh.service` and `ssh.socket` listeners, service name `ssh/tcp`, legacy `iptables-multiport` action and mismatches. `ssh_protection_browser.cjs` checks the warning before package installation, different ports, denial on partial responses and availability of lifting an existing ban.
- Run `lab_ssh_config.py` only in disposable QEMU without a default route and with console access and test accounts. It modifies guest SSH and PAM configuration, checks a fresh sign-in and restores settings without the panel. Set `ARIVO_LAB_SSH_METHODS=1` in the guest to test removing the key requirement, switching to passwords, restoring keys and disabling passwords again. The disposable account password stays with the test client. For independent sign-in rule rollback, set both `ARIVO_LAB_SSH_ROOT_ONLY=1` and `ARIVO_LAB_SSH_AUTH_EXPIRY=1`. The scenario stops both test panels, waits for the system timer and checks a new root sign-in with the retained key. For a separate system socket test set `ARIVO_LAB_SOCKET=1` in the guest. For rollback with both SSH and the panel stopped use `ARIVO_LAB_SSH_STOPPED=1`. Never run these checks on a production server.
- In a clean VM without a network adapter, `ARIVO_LAB_VM=yes ARIVO_LAB_SSH_ROOT_ONLY=1 ARIVO_LAB_SSH_PORT_CASE=main python3 -B tests/lab_ssh_config.py` tests port changes over HTTPS. Choose `main` for the main file or `include` for `sshd_config.d`. Variants `main-timer` and `include-timer` verify port restoration and fresh sign-in after stopping both test panels. Start on port 22, with UFW disabled and an isolated guest console. Use a separate image for each test.
- Use `socket` and `socket-timer` in the same command for an active, enabled `ssh.socket` with the stock generator and IPv6 loopback. The [port scenario](lab_ssh_ports.py) creates one dual-stack override and verifies both addresses, file ownership, the original session and a new connection. Add `ARIVO_LAB_SSH_SYNC=1` for a coordinated change with a live stock Fail2ban `sshd` jail, no bans and no active ban chain. For a jail-only change run `ARIVO_LAB_VM=yes python3 -B tests/lab_ssh_protection_ports.py` in a separate guest. The initial port is 22, the executor uses the all profile and the test user has passwordless sudo inside the disposable guest. Check both nftables and iptables-multiport. On a journal-only image configure the Fail2ban systemd backend before starting the test.
- [SSH browser coverage](ssh_ports_browser.cjs) uses controlled responses for source changes, slow protection status, an interrupted request, recovery and links to a specific server. It does not replace the installed guest checks.
- In separate clean QEMU, `ARIVO_LAB_VM=yes ARIVO_LAB_SSH_ROOT_ONLY=1 python3 tests/lab_ssh_config.py` checks active root key sign-in, rejection after loss of the verification session, confirmation in another session and restoration. OpenSSH 8.9 covers general settings. Version 9.1 or later also tests adding the key source, recreating a group, a regular user signing in with a new key, notifications and revocation. The guest must have loopback only. Install a test build with all local permissions.
- For real Fail2ban without changing the disposable VM’s network rules, run `ARIVO_LAB_VM=yes python3 tests/lab_ssh_fail2ban.py PACKAGE_DIRECTORY`. Prepare the Ubuntu packages listed in the scenario. The server uses a separate network namespace. The check runs over a UNIX socket.
- Run `ARIVO_LAB_VM=yes ARIVO_LAB_RETENTION=yes python3 tests/lab_cleanup_server.py` only in a new disposable offline QEMU guest. It checks refusal on a mounted directory and invalidation of prior approvals when saving again. It then actually rotates the journal, deletes selected test files and runs reporting and automatic deletion in different minutes. Never run it on a working system.
- To check a live route, select a proxy during installation in a separate VM with Docker, Compose, restic and test image `arivo-test:local`. In `tests/lab_deploy.py`, set `ARIVO_TEST_BACKUP_PROXY=caddy` or `ARIVO_TEST_BACKUP_PROXY=traefik` for additional scenarios. Use `ARIVO_LAB_VM=yes` only in a disposable `arivo-lab-*` VM without external networking. Prepare a panel with app and backup permissions, test HTTPS and local `.test` names. The [scenarios](lab_backup.py) verify routes, redirects after restart and volume contents.
- `cleanup_controls.cjs` checks source selection, fresh review after retention changes and Moscow time in a browser with another time zone. `journal_controls.cjs` checks system journal filtering. `lab_docker_logs.py` verifies effective Docker and Compose rotation settings and absence of changes to the running container during inspection.
- [Reinstall after update](lab_reinstall.py) runs separately in clean offline QEMU. In the guest run `ARIVO_LAB_VM=yes python3 tests/lab_reinstall.py ./a ./b ./c` as an unprivileged user with sudo access. Prepare three compatible builds in ascending version order, directories `packaging` and `i18n`, file `tools/i18n.py` and all ready `CHANGELOG*.md`. The guest signs them with a disposable test key, installs A, updates to B, checks a rejected first start of C and successfully reinstalls C. Failure must retain the option to return to A. Successful reinstall must block skipping B on rollback.

<a id="выбор-образов-шаблона"></a>

## Template image selection

The [tag rules](../src/template_tags.rs) cover all bundled recipes. The [review tests](../src/template_update.rs) check linked images, changing digests, frozen revisions, backups, compatibility and stale approvals. [Controlled Chromium](template_tag_controls.cjs) tests keyboard use, languages, blocked plans and recovery after a lost response. [API and MCP](network_permissions.py) use a temporary panel and a test executor.

For the [installed image lab](lab_template_images.py), start with a clean committed checkout containing the previous tag. On Linux x86_64, run `bash tests/build_template_image_lab.sh /tmp/arivo-tag-fixtures` with a **new** output directory. Both binaries embed the same [local recipe](fixtures/template-images.yaml). Only the candidate also embeds a [linked-services fixture](fixtures/linked-images.yaml). These files replace template inputs in private build copies. The real panel, agent, executor and update code stay intact. The small test services use BusyBox. They exercise image selection and recovery without running the upstream apps. Never copy these binaries into release assets.

Copy both binaries and the current checkout to a fresh, offline `arivo-lab-*` Ubuntu VM without Arivo, with Docker, Compose, the `arivo-test:local` image from [the installation checks](ci_install.sh), restic, OpenSSL, Node.js, Python 3, Playwright and its Chromium build. Use an ordinary test user with passwordless sudo inside that VM only. From the checkout, run `ARIVO_LAB_VM=yes python3 -B -u tests/lab_template_images.py /tmp/arivo-tag-fixtures/previous /tmp/arivo-tag-fixtures/current`. This installs services, a disposable signing mirror, a registry on loopback and temporary CA trust. Destroy the guest and delete both test binaries after the run, including on failure.

The test uses the real updater and an unchanged repository tag to distinguish a new version from a moved tag. It waits for the scheduled check, opens and cancels offers in both views, verifies instance isolation and checks a confirmed switch and rollback with live image IDs, HTTP responses and persistent data. A skipped lab or a simulated reply is insufficient for these scenarios.

Use the same private fixture binaries in a second fresh guest for [older reader and agent compatibility](lab_template_compat.py). Run `ARIVO_LAB_VM=yes python3 -B -u tests/lab_template_compat.py /tmp/arivo-tag-fixtures/previous /tmp/arivo-tag-fixtures/current`. The two agents use separate executor roots on one guest with a shared Docker daemon. The older peer must reject an explicit tag before pausing the source, accept a compatible catalog copy and restore its data. A current peer must keep the tag. After binary rollback, verify the untagged backup with the older reader. Destroy the guest after the check.

For the [upstream storage check](lab_template_storage.py), use a separate offline guest with the regular candidate, a fresh local panel, the full permission profile and managed Traefik as described below. Preload n8n, runners, PostgreSQL and the Immich PostgreSQL image at the exact references in the bundled templates. Run `ARIVO_LAB_VM=yes RUNNER_TEMP=/tmp python3 -B -u tests/lab_template_storage.py`. The test recreates the Immich database service only, checks a saved SQL row, deploys the complete n8n stack through Arivo, removes it with data retention, rejects a different tag and verifies the row after reinstall. Destroy the guest and its volumes even on failure.

<a id="маршруты-traefik-и-3x-ui"></a>

## Traefik routes and 3x-ui

The installed `proxy-traefik` suite runs [route ownership](lab_route_guard.py) and [the route editor](lab_route_editor.py) on a fresh machine. It uses a real external systemd service, disposable Docker containers, TCP and UDP clients, WebSocket, SNI, application routes, the protected Dashboard API and a test redirect. The [member tests](dashboard_permissions.py) use local mTLS and a controlled executor. The [browser checks](node_route_controls.cjs) and [Dashboard controls](dashboard_controls.cjs) use synthetic responses.

Run `ARIVO_LAB_VM=yes python3 -IBu tests/lab_dashboard_domain.py` as `runner` with passwordless sudo inside a fresh, disposable Ubuntu 24.04 amd64 QEMU guest named `arivo-lab-*` with loopback only. Install a native local panel with the all profile and managed Traefik. Leave the owner unregistered and ports 80, 443 and 18080 free. Put the verified Traefik archive at `/var/lib/arivo-executor/traefik.tar.gz` with root ownership and mode 0600. Provide Node, Playwright, Chromium and `certutil` in the guest. The [domain test](lab_dashboard_domain.cjs) uses a temporary browser trust database. It checks a separate domain, sign-in, reload, logout, a fresh bookmark and the official filtered lists. The [startup check](lab_route_start.py) stops the managed proxy, temporarily occupies its test port and verifies that a failed start restores both files and the previous boot policy. A separate confirmed start must serve the original sites. Destroy the guest and its credentials afterwards.

The two [REALITY scenarios](lab_node_reality.py) require **separate disposable Ubuntu 24.04 amd64 guests**. Run both before accepting changes. Each guest must have no external adapter or default route, a hostname beginning with `arivo-lab-`, cgroup v2, Docker with Compose, the `arivo-test:local` image from [installation tests](ci_install.sh), Python 3, OpenSSL, curl with HTTP/2, Node.js, Playwright and its Chromium build. Use a regular guest user with passwordless sudo and a writable checkout. Install a locally signed candidate as a fresh native localhost panel with `--profile all --proxy traefik`. Leave the owner unregistered and ports 80 and 443 free. Copy the verified Traefik archive to `/var/lib/arivo-executor/traefik.tar.gz` with root ownership and mode 0600.

Stage the official 3x-ui and Xray archives as `x-ui-linux-amd64.tar.gz` and `Xray-linux-64.zip` in the kit directory. The test verifies their SHA-256 values and the Pebble archive used by [the isolated CA](lab_proxy_acme.py). For the managed case, preload the template image `ghcr.io/mhsanaei/3x-ui:v3.13.0` for Linux amd64. The test verifies the image ID. From the checkout, run one command per guest.

```sh
ARIVO_LAB_VM=yes RUNNER_TEMP=/tmp PEBBLE_ARCHIVE=/opt/kit/pebble.tar.gz python3 -B -u tests/lab_node_reality.py external /opt/kit
ARIVO_LAB_VM=yes RUNNER_TEMP=/tmp PEBBLE_ARCHIVE=/opt/kit/pebble.tar.gz python3 -B -u tests/lab_node_reality.py managed /opt/kit
```

Only the fixture owner sets the test user's REALITY target in 3x-ui. In the managed case the [installed browser](lab_node_routes.cjs) selects the two websites and opens [the official Dashboard](lab_dashboard.cjs). Install `certutil` from `libnss3-tools` in both guests. [Chromium](lab_public_sites.cjs) uses a temporary NSS database for the two guest CAs. Both placements must pass simultaneous HTTPS and VLESS requests on TCP 443 and private-port checks. In the renewal window, restart Traefik and verify automatic issuance of a new leaf at the internal and public entrances. The test leaves the clock and ACME storage untouched.

The [interactive installer check](lab_dashboard_install.py) needs a separate fresh guest with the test account `runner` and a locally signed `./channel/install.sh` and `./channel/uninstall.sh`. Run `ARIVO_LAB_VM=yes python3 -B tests/lab_dashboard_install.py` before installing Arivo. It installs and removes the panel several times. Destroy every guest, including its keys and test data, after the run even on failure.

<a id="сетевые-шаблоны"></a>

## Network templates

- [Network template backup tests](cases/recovery_network.rs) check release and image identity, refusal after file changes, preserved transfer restrictions and isolated API responses. The [installed panel](lab_network_templates.py) covers restic writes, restoration, cleanup and an update plan for the current app.

- [Unit checks](cases/network_templates.rs) cover private address bindings, both protocols, system restrictions, initial password and reapplying current rules after rollback.
- [Chromium](network_templates_browser.cjs) checks network selection, busy port rejection, mobile layout and navigation from the port list. [HTTP and MCP permissions](network_permissions.py) use mTLS to a test agent and a temporary executor.
- [Isolated clients](network_clients.py) run a real Tailscale client through Caddy and check DNS over TCP and UDP from two sources. The [installed panel](lab_network_templates.py) checks restart and update, restart after revocation, port closure when CoreDNS stops and unchanged host DNS. This scenario runs only on disposable GitHub-hosted runners.
- `bash tests/catalog_sign.sh` signs both revisions with a disposable key. For model checks alone run `cargo test --locked docker_compose_validates_each_rendered_template -- --ignored`.

<a id="перенос-между-серверами"></a>

## Transfer between servers

- [State and transport](cases/migration.rs) exercise real mTLS channels and two separate agents with test executors. Checks cover revocation, source change rejection, recovery after failure, duplicate start prevention and state after lost confirmation.
- [Repository transfer](../src/migration_files.rs) uses two temporary directories and real restic where available. Checks cover reading SQLite, a control file and a secret value, wrong passwords, chunk order and limits. [End-to-end transfer](cases/migration_wire.rs) also sends encrypted data between agents over mTLS and reads a known SQLite row through a temporary HTTP handler on loopback.
- The [installed panel and second agent](lab_migration.py) run on one disposable GitHub machine with separate databases, executor directories, project names and volumes. Checks cover source recovery after destination failure, API, MCP, approval, HTTP and SQLite reads on the new server. The [database test](lab_backup.py) also verifies known PostgreSQL and MariaDB rows in an independent copy.
- The [browser](migration_browser.cjs) checks server selection, modes, required consent, keyboard access and layout at 375 pixels. This suite controls responses to the new operation.

<a id="автоматизация-участника"></a>

## Member automation

- [Step recovery](care_recovery_browser.cjs) distinguishes a confirmed pre-dispatch failure, an uncertain response and repeated verification of an already applied operation. The mTLS scenario in [automation_scenarios.py](automation_scenarios.py) checks original parameters, retained ID and absence of duplicate commands after lost confirmation.

- [Server tests](automation_scenarios.py) simulate a post-installation error and panel interruption. A stale pause confirmation must leave the rest of the plan intact. They verify profile, rule and plan isolation and exclude hidden instances from backup and update choices.
- The [permission matrix](workflow_access.test.mjs) checks independent assignments, denials and nested actions. [Chromium](member_workflows_browser.cjs) opens temporary sessions for the owner and two members and tests retry after a lost response, approval, denial and mobile layout. It needs no outbound channel or package installation.

<a id="карта-инфраструктуры-и-пользователи-linux"></a>

## Infrastructure map and Linux users

- [Connections](../src/topology.rs) tests a chain spanning domain, route, port, app, database and volume. [API checks](insights_scenarios.py) and [two mTLS agents](agent_scenarios.py) cover manual links, project and server restrictions, hidden unrelated nodes and key approval.
- [SSH](../src/ssh_access.rs) uses fixture files and disposable public keys only. The [installed scenario](lab_os_access.py) is limited to a disposable GitHub Actions machine. A separate sshd runs on loopback with a test account, dedicated keys, configuration in a separate mount namespace and a real access expiry test.
- [Chromium checks](server_browser.cjs) cover search, the map, warning before stop and mobile SSH issuance and revocation with controlled responses.

<a id="компоненты-развёртывания-и-готовые-обновления"></a>

## Deployment components and prepared updates

- [Wizard](deploy_tools_browser.cjs) and [build checks](dependency_update_browser.cjs) use local Chromium responses. They exercise screen sizes, refusal to install from unverified sources, draft retention, SMART retry, rejection on version change and fetching a current report.
- [Package permissions](control_scenarios.py) and [separate deployment approval](insights_scenarios.py) run over HTTP and MCP. [Transaction tests](package_manager_test.py) use fixtures without changing system packages.
- [Commit and tag changes and Compose recovery](lab_dependency_update.py) run only through Git, Docker and registry installation scenarios in a disposable lab. They verify ordinary and delegated installation, preserved variables, no project execution during checks and binding the report to the current build.

<a id="проверки-0100"></a>

## 0.10.0 checks

- [Upgrade on one database](upgrade_scenarios.py) checks owner sign-in, rule and schedule preservation, key permissions, journal, replay and SQLite integrity. For verified local Linux binaries, run `python3 tests/upgrade_scenarios.py ./v0.3.3/arivo ./v0.7.0-rc.1/arivo ./target/debug/arivo`. Pass executables in upgrade order. The test uses a temporary directory, listens on loopback only and installs no services.

- [Service and timer](lab_systemd.py) runs only on a disposable GitHub Actions machine. It checks ports, autostart without restart, limits, logs, revocation and key restrictions.
- [Deployment](lab_deploy.py) writes 4 MiB to a test Compose volume and checks ownership and growth. [Selective cleanup](lab_cleanup.py) preserves every object outside the approved list. [File replacement](cases/cleanup.rs) is checked even with identical size and modification time.
- [Forecast and scan](../src/disks.rs) tests gaps, spikes, repeat measurements, unrelated labels and load limits. [SMART and mount checks](../src/storage_devices.rs) use synthetic data and failures without changing physical disks.
- [Chromium](hardware_browser.cjs) checks mobile layout and two-stage confirmation with controlled responses. [HTTP and MCP](insights_scenarios.py) check denial for restricted keys, including through the scheduler.

<a id="проверки-090"></a>

## 0.9.0 checks

- [State and access](insights_scenarios.py) covers report identity against a release, temporary warning deferral, journal filters and API and MCP denials.
- [Agent scenarios](agent_scenarios.py) use real local processes and mTLS. For availability, a separate test executor reports a registered .invalid name. The measurement distinguishes missing DNS from an unavailable observer. No external server is required.
- [Private Git](lab_git.py) verifies lockfile association with a commit and PR links through a registered connection. [Web route diagnostics](lab_proxy.py) and [process checks without a website](lab_maintenance.py) run after installation on a disposable machine.
- [Update proposals](cases/dependency_edit.rs) use temporary Git and a local npm registry. Checks cover exact files on a separate branch, replay, base changes, collisions and redaction of private strings. [HTTP and MCP](dependency_scenarios.py) exercise delegation over mTLS and owner-only token entry. The [browser](dependency_edit_browser.cjs) checks selection through search, approval and mobile layout. In a disposable Linux lab, [lab_git.py](lab_git.py) uses separate read and write tokens over local HTTPS.
- The [interface](insights_browser.cjs) covers navigation from a chart to the journal, PR source address, deferred warnings, missed measurements and mobile diagnostics. Server management is simulated here.

<a id="проверки-080"></a>

## 0.8.0 checks

- [System packages and queue](lab_maintenance.py) run on a disposable GitHub machine with real APT and Docker. Keep test component installation and tag replacement on the second of three test containers off production machines. The reboot request deliberately lacks confirmation.
- `python3 tests/package_manager_test.py` checks the system lock between processes, dependency selection, holds, version substitution and window boundaries without changing packages.
- Only on disposable Ubuntu named `arivo-lab-*` with loopback alone, run `ARIVO_LAB_VM=yes python3 -B tests/lab_packages.py` from the repository root as an unprivileged user with `sudo -n`. Prepare systemd, APT, python3-apt, dpkg-deb, GnuPG and a clean panel installation on port 8731 with `--profile all`. This scenario adds a local signed source and installs test packages including an empty file with mode 4755. It checks denial without permission, single and mixed plans, busy dpkg, partial execution, changes to the package set and verified configuration completion through a separate agent on the same machine. Destroy the guest afterward.
- [API and MCP permissions](control_scenarios.py) verify that app access leaves OS changes unavailable and an individual key cannot select a component outside its allowed list.
- The [browser](system_browser.cjs) uses controlled responses for installation, reboot and group updates. A disposable machine separately tests installation. The Rust test simulates the boot identifier and never performs a real reboot.

<a id="проверки-070"></a>

## 0.7.0 checks

- `bash tests/catalog_sign.sh` generates disposable keys. It leaves the release key unused. The script checks signed catalog compatibility with Rust and rejection of mismatched keys. `python3 tests/catalog_updates_test.py` uses PyYAML and fixture registry responses.
- [Changed template checks](check_catalog.sh) require a disposable GitHub runner. They run Docker Compose, recreate containers with the same volumes and read known test files. The [installed app test](lab_catalog.py) models an earlier revision in test project data and checks image preservation, HTTP and rejection of a repeated apply.
- The [UI](catalog_browser.cjs) checks file selection, repository configuration, mobile forms, restoration and explicit major version confirmation. Executor changes are simulated. The signature of an actual release catalog is verified separately [after publication](public_install.py).
- For regular Rust tests install restic in `/usr/bin` or set `ARIVO_TEST_RESTIC` for the test process. Checks cover SQLite WAL, reconnecting, wrong passwords and preservation of other apps’ snapshots. The [disposable machine scenario](lab_backup.py) checks restored containers and reads PostgreSQL and MariaDB records. Keep it separate from an owner’s installed panel.
- Optional `python3 tests/backup_providers.py` requires a separate environment with `moto[s3]`, `flask`, `flask-cors`, `asyncssh`, OpenSSL, OpenSSH and restic. It launches temporary services on 127.0.0.1. Use temporary certificates, SSH keys and a test directory to protect live keys. If needed, set the restic path in `RESTIC_BINARY`.

<a id="проверки-040"></a>

## 0.4.0 checks

- [Wizard without Git](source_controls.cjs) and [installed panel](lab_deploy.py) cover relative paths, rejection of links and paths beyond the root, YAML paste and upload, clearing confirmation and retaining the uploaded version.
- [Wizard access](access_controls.cjs) and [provider links](source_links.test.mjs) check custom addresses, base paths, SSH and absence of tokens in links, launch data and browser storage.
- [Local Git](lab_git.py) and [private registry](lab_registry.py) launch temporary HTTPS test services. They check one-time and saved access, exact commits, separate Git and Compose image connections, version checks, update and revocation.
- For tags with prerelease suffixes, [public installation](public_install.py) contacts only the matching release. Stable channel verification is independent.

<a id="проверки-033"></a>

## 0.3.3 checks

- [Instance controls](lifecycle.cjs) test disconnection during dispatch, temporary 502, repeated operation ID, another server tab, refresh without F5 and recovery after reload. [API tests](cases/node_operations.rs) verify result retrieval and exactly one execution.
- [Removal through the UI](instance_removal.cjs) and [removal in a VM](lab_remove_instance.py) exercise data retention choices, deleting prod and the last instance, preserving neighboring services, rejecting a changed state, reconnecting volumes and protecting unrelated data.
- [Domain detachment](domain_detach.cjs) checks primary name changes, retaining an unassigned address, route inspection and rejection of outdated confirmation.

<a id="проверки-032"></a>

## 0.3.2 checks

- [Proxy switching](proxy.cjs) and [tab reload after F5](proxy_bootstrap.cjs) check reconnection without resending the command, timer expiry and a stale plan in another tab. The [HTTPS lab](../docs/proxy-testing.md) switches through the panel’s own domain with an open metrics stream.
- [Service sorting](service_sort.cjs) covers live data, zeros and missing values, search, filters, keyboard and narrow screens. [Tab scenarios](session_controls.cjs) cover returning to a page, switching servers and refreshing after closing a dialog.
- [Update tests](cases/update.rs) cover emergency backup, stopping before restoration and result identity for a specific attempt. [VM upgrade](lab_upgrade.py) checks app operation before version change and after rollback.

<a id="проверки-031"></a>

## 0.3.1 checks

<a id="шаблоны-и-прямые-порты-приложений"></a>

### Templates and direct app ports

Regular `cargo test --locked` checks [24 recipes, privilege restrictions, secrets and the Outline certificate](cases/templates.rs), [TCP and UDP conflicts](cases/direct.rs) and rebuilding bindings during rollback. To validate rendered models with installed Docker Compose, run `cargo test --locked templates:: -- --include-ignored`. It runs `docker compose config -q` without downloading images or starting services.

[browser.cjs](browser.cjs) checks the real panel catalog and mobile forms. [template_controls.cjs](template_controls.cjs), called from [controls.cjs](controls.cjs), simulates executor responses for stale previews, connection data generation and port editing. See [http_scenarios.py](http_scenarios.py) for HTTP API and QR code checks.

For launch checks on a disposable AMD64 machine with Docker, save the test models and pass them to [templates_docker.py](templates_docker.py). Use only files created by the test in a fresh directory. Actual instance directories contain secrets.

On GitHub-hosted runners, the Immich check requests the pinned Valkey image from Docker Hub. If Docker Hub reports a pull rate limit, the test requests the identical digest through `mirror.gcr.io` once. Other fetch failures still fail the test. The installation catalog keeps the original registry.

```sh
fixtures="$(mktemp -d)"
ARIVO_TEMPLATE_TEST_OUTPUT="$fixtures" cargo test --locked docker_compose_validates_each_rendered_template -- --ignored
python3 tests/templates_docker.py "$fixtures" telemt outline postgres
python3 tests/templates_docker.py "$fixtures" wg-easy amneziawg --vpn
```

The scenario downloads missing images, disables automatic restart and host port publication and uses an internal Docker network. It checks container state, configured health checks and listening sockets. For Outline, it creates a key through the API with certificate verification. Afterward it removes test containers, networks and volumes. Images stay cached. The `--vpn` flag allows `NET_ADMIN` within the container namespace and TUN for AmneziaWG. For Plainstats, pass `--plainstats-image` with a local image from commit `PLAINSTATS_COMMIT` in [templates.rs](../src/templates.rs). This test excludes external client connections and access from the internet.

The [Arivo CI workflow](../.github/workflows/ci.yml) checks pushed branch commits and separately the merge result of every PR, including same-repository PRs. Each binary runs on its target architecture. Regular checks need neither a version tag nor a release key.

- In target branch protection, require **Arivo CI gate** and an up-to-date branch. The status aggregates all mandatory jobs and both architectures. A skipped, cancelled or failed job blocks release. If parents change during checks, refresh the PR and wait for the new result.
- PR checks [verify](ci_revision.py) the merge revision and both parents. A regular branch run alone cannot prove compatibility with the target. [Catalog PRs](../docs/catalog.md) have another explicit run with the same tests and fresh SHA verification. Check the logic locally with `python3 -B tests/test_ci_revision.py`.
- x86_64 and ARM64 build independently. After static linking, HTTP and load checks, each provides its binary and SHA-256. x86_64 installation starts as soon as its build is ready. In parallel, each architecture’s inventory runner publishes its report, then builds a [synthetic predecessor](build_baseline.sh) from the same revision using the same Rust and `Cargo.lock`. The clean [upgrade and rollback test](lab_upgrade.py) machine waits only for its pair and verifies architecture and SHA-256 for both files. `arivo-prior-*` artifacts stay separate from release `arivo-linux-*` artifacts.
- Branches use Cargo and npm archive caches. On pushes to branches in the main repository, Chromium is cached by platform and `package-lock.json`. Installation verifies browser startup. Tags skip cache restoration. Arivo binaries and `target` from previous runs are never reused.
- In addition to the synthetic predecessor, separate fresh machines test upgrades from published versions `v0.3.3` and `v0.14.0-rc.1` on x86_64 and ARM64. Local test servers exercise S3 and SFTP in an isolated CI environment.

<a id="параллельные-проверки"></a>

### Parallel checks

When adding a scenario, follow the [test timing and CI guide](../docs/testing-ci.md).

Regular and coverage builds run the same groups on separate disposable machines. Each group prepares its own data. They share no ports, Docker daemon, owner session or installation directory.

| Group | Coverage |
|---|---|
| `apps` | Bootstrapper, network access, services, deployment, installed browser test with Git, reinstall, rollback and panel removal. Only the static build runs the panel container. |
| `lifecycle` | Domains and Caddy, instance removal, log rotation, panel access, Git Compose rollback, route restoration after restart and external containers. |
| `server` | Catalog, maintenance, systemd, API controls, Git, cleanup and private registry. |
| `data` | Outline and Headscale clients, network templates, migration and data recovery. Only the static build runs the full SQL scenario. |
| `ssh` | Accounts, actual temporary access expiry, key changes, session isolation, Linux password and terminal window. |
| `proxy-none`, `proxy-caddy`, `proxy-traefik` | One machine per initial mode. Engine changes and recovery stay on that machine. |

The [full installation scenario](ci_install.sh) without a second argument retains sequential operation for a dedicated lab VM. Test apps exit on TERM. A separate check compares graceful exit with forced termination of a stuck container.

[Git fixtures](lab_examples.py) prepare separate temporary HTTPS repositories on each machine. `apps` runs `browser` mode with real Docker, Compose and systemd. `lifecycle` runs `compose` mode with API checks and panel restarts. Compare `playwright` and `git_compose` in the two reports. These intervals can overlap.

[Browser tests](ui_runner.cjs) use one Chromium process. The live panel and controlled-response suites run concurrently in isolated contexts. You can still run individual files with `node`.

[Coverage](coverage.sh) uses one pair of instrumented executables. Alongside installation groups, `core` runs Rust, HTTP, mTLS, ACME and live proxy tests, with `browser` for browser coverage. Each runner merges raw profiles locally. The aggregate report requires all ten profiles, matching checksums and revision and all V8 suites. Missing suites, duplicate files or incompatible versions fail the check. Local `bash tests/coverage.sh` still supports partial coverage.

Before distribution to runners, [installation copy preparation](coverage_copy.sh) checks the 64 MiB limit and matching LLVM counter sections. Debug names and coverage mapping tables stay in the original ELF for the aggregate report. Only the instrumented pair on Ubuntu 24.04 uses linker packing of relative relocations. Release builds omit this flag.

<a id="личные-шаблоны-и-профили-запуска"></a>

### Personal templates and launch profiles

- [Server checks](../src/personal.rs) and [profile detection](../src/code_profiles.rs) use fixtures. They check commands, variables, Compose restrictions, rejection after state changes and isolation of published files.
- [HTTP and MCP](insights_scenarios.py) check permissions, revalidation and owner decisions. The [browser](personal_browser.cjs) checks the personal catalog, required fields, bot form without an incoming address and switching to webhook mode.
- The [installation scenario](lab_personal.py) runs from the disposable Git lab. It starts two independent test processes and two stacks with separate volumes. Telegram and Discord receive no requests.

<a id="зависимости-и-сборка"></a>

### Dependencies and builds

- CI checks `Cargo.lock` through `cargo audit` and UI tools through `npm audit --include=dev --audit-level=high`. Review package maintenance warnings against the target build graph. For example, `chrono` remains an optional dependency in the lockfile.
- For each architecture, `arivo-dependencies-<architecture>` contains Rust dependencies, Go and proxy module versions, raw `govulncheck` reports and the decision in `proxy-review.md` and `proxy-review.json`. The [proxy check](audit_proxies.py) compares the archive version, architecture and SHA-256 with the installer. CI separately reads Caddy and Traefik release metadata for both architectures. If insufficient, verify the archives manually.
- The [temporary prerelease decision](proxy_review.json) covers only the named build and advisory IDs. New matches, matches on another build, expiry or hash mismatch block publication. Stable release with matches requires a separate decision. Test this logic offline with fixtures using `python3 -B tests/test_audit_proxies.py`.

<a id="проверки-030"></a>

## 0.3.0 checks

- [Compare publication modes](../docs/proxy-testing.md) describes three installations from one binary, project launch and access tests. Direct mode includes [reservations and conflict checks](cases/direct.rs). Both proxies use real HTTP requests, TLS, paths, aliases, WebSocket, streaming responses, cookie filtering and failure recovery.
- A [separate Pebble lab](../docs/proxy-acme.md) checks certificate issuance and renewal, preserved trust after switching and CA failure. No live keys or DNS are required.
- [Port management](lab_ports.py) checks ownership, Docker and UFW. [Emergency rollback regressions](cases/netchange.rs) cover manual edits, boot after interruption, snapshot protection and a single journal event. Checks between two VMs and physical restarts need an isolated environment.
- Browser checks cover [proxy selection and direct publishing](proxy.cjs), [rule changes with confirmation](ports.cjs), [desktop and phone guidance](tooltips.cjs), [direct HTTP on a test IP](http_ip_browser.cjs) and [tab cookie scope](browser.cjs).

<a id="проверки-021"></a>

## 0.2.1 checks

- [Owner sign-in](http_scenarios.py) and [browser tests](browser.cjs) check password changes, QR and 2FA code reuse, registration and removal of virtual WebAuthn keys, session-bound confirmation and revocation of other sessions.
- [Domain confirmation](cases/access.rs) covers public IP retention, previous installations and protection of the current address. [Real Caddy](lab_access.py) accepts requests from two source IPs and discards a substituted address. A direct call to the local port is excluded from Caddy requests.
- [UFW rules](ufw.sh) use an unprivileged simulation. Tests cover profiles, ranges, address families, absence of a terminal, retention of a renamed rule and rollback after partial failure. [Executor checks](../src/firewall.rs) exclude third-party proxies, local names and stale confirmations.
- [Log exports](../src/download.rs) check file boundaries, build errors and sensitive text redaction. Tests inspect real files in an [installed panel](installed_browser.cjs) and [container](lab_panel_container.py).
- [UI scenarios](controls.cjs) check updates without manual reload, retention of an open form, hiding an old plan and confirming network changes.

<a id="наблюдение-и-автозапуск"></a>

## Monitoring and autostart

- [State and charts](server_observation.cjs) cover owner interactions with mouse, keyboard and touch, node selection, CPU gaps, unavailable data and absence of reboot commands. Chromium requests are intercepted before network access. On first sign-in to an installed panel, [accessible name checks](first_choice.cjs) open **Quick actions**, locate a single visible button by task wording and verify focus at the destination. Human comprehension is assessed separately.
- [Startup prediction](lab_startup.py) runs only inside disposable QEMU without a default route. The `prepare` phase installs test units, containers and an extra monitoring agent. Between `prepare` and `verify` the lab reboots only this VM. It verifies a fresh boot ID, unit state, preserved container IDs and restored agent connectivity. The script itself contains no reboot command.
- [Monitoring cost](lab_panel_cost.cjs) compares regular builds on one isolated guest with identical services. A Docker invocation counter inside the guest records one operation character without arguments. For the executor, it reads `NAccepted` from the systemd socket. The same panel PID is verified before and after each interval. Keep this test off production servers.

<a id="какие-сценарии-проверяются"></a>

## Scenario coverage

| Area | Expected result | Where |
| --- | --- | --- |
| Initial installation | Bootstrapper, release description, signature and archive are verified before installation. Changing any of the four files stops launch. For an occupied 8731, the existing listener stays and the owner signs in on another port. | [Bootstrapper](lab_bootstrap.py), [install and upgrade](lab_upgrade.py) |
| Private IP and port forwarding | Standard installation supports HTTPS by IP with SHA-256 and server name verification. Checks cover an extra forwarding address, Host substitution rejection, session revocation, restart and port closure. | [LAN](lab_lan.py), [access rules](cases/access.rs), [UI links](controls.cjs) |
| Domain list | Add 100 names and several zones on an empty server. Verify search, selection across pages, batch assignment, stale form rejection, all 100 HTTPS responses, preserved PID and release of names for reuse. | [Domain list](../src/catalog.rs), [browser](browser.cjs), [HTTPS](lab_domains.py), [installed panel](installed_browser.cjs) |
| Telegram and charts | After chat cleanup, the bot can still address the old menu. Check a fresh /start message, rejection of zero ID, deletion only after reply, chart changes within a minute, text on image rejection and emphasis boundaries around emoji. Six PNGs are checked for content, dimensions and graph gaps for missing samples. | [Bot API simulation](cases/telegram.rs), [rendering](../src/chart.rs) |
| Channel delivery | Discord acknowledges messages, accepts a daily PNG report, keeps the thread and handles rate limits. Separate checks cover text fallback, independent queues, refusal after SMTP DATA, safe HTML and preserved webhook body and key on retry. | [Discord, webhook and mail](cases/channels.rs), [SMTP](cases/notify.rs), [browser settings](controls.cjs) |
| Multiple domains | Check sign-in on two domains with retained IP, separate sessions, name conflicts, primary selection, redirects, localhost access and local certificate verification. | [Panel addresses](lab_access.py), [sites](lab_domains.py), [UI](controls.cjs) |
| Telegram | A Bot API simulation checks buttons, editing one menu after restart, replacement of a deleted message, keeping notifications, limits and a stalled webhook. Unrelated requests and unknown actions are ignored. | [Bot scenarios](cases/notify.rs), [transport](../src/notify.rs) |
| Panel in Docker | Verify occupied name, terminal choice, absence of elevated privileges and Docker socket in the web process, reinstall retaining sessions, three app launch methods, mode changes and removal. | [Container installation](lab_panel_container.py), [public installation](public_install.py) |
| External services | Management permission is required for changes. Verify revocation, ID changes, start, stop, restart, single and group Compose updates, preserved volumes and recovery of the previous container. A TLS registry tests digest updates and refusal after a tag changes. | [Containers](lab_external.py), [registry](lab_registry.py) |
| Settings and versions | Styled lists support keyboard use. Release checks start no installation. F5 during a port change never repeats deployment. Transient stream closure stays hidden while an actual disconnect is visible. Verify the release history signature and matching checked and fetched commits. | [Browser](controls.cjs), [Git](lab_git.py), [signature](cases/update.rs) |
| Access selection | The interactive installer covers both modes. UI checks include switching HTTPS without restart, blocking changes over a network address, adding a second IP and validating the chain against a downloaded certificate. | [Installer](ci_install.sh), [certificate and address](lab_lan.py), [UI](installed_browser.cjs) |
| Sign-in | A code works once. Check password-only sign-in, TOTP, F5 just after login and after code change, stale tab warning before OTP use, rejection of duplicate codes, WebAuthn cancel and retry, recovery, session expiry and revocation. Neither a header nor a cookie alone grants browser session access. | [HTTP](http_smoke.py), [contracts](http_scenarios.py), [Chromium](browser.cjs), [Rust](../src/auth.rs) |
| Metrics | Host and project history grows with the browser closed. Both running services are measured while the list is visible. Only the selected one remains in background collection and history. Check PID changes, counter resets, restart, chart gaps and both traffic directions. | [Services](lab_monitoring.py), [collector](../src/metrics.rs), [timeline](history.test.mjs) |
| Logs | Open the system journal without selecting a service. Three clients read 5,000 lines through a single process. A slow client gets a gap marker. Closing the final view frees the source. HTML-like text remains plain text. | [Docker stream](lab_stream.py), [queues](../src/logs.rs), [browser](installed_browser.cjs) |
| Audit | Sign-in events contain the supplied username, reason and connection address. Client headers cannot override the IP. Passwords and sign-in codes are absent from logs. | [HTTP](http_scenarios.py), [UI](browser.cjs) |
| Permissions and replay | Monitoring grants no restart permission. Only the authorized service’s PID changes. A repeated ID executes once and changed parameters are rejected. | [Inventory](lab_services.py), [HTTP](http_scenarios.py) |
| Deployment | Simple and Advanced modes retain values. Jobs remain visible on other pages and after F5 without duplicate launches. One project uses Compose, Docker and systemd. Check limits, volume protection, Compose edits after preview, build failure, failed HTTP health check, manual rollback and startup after an external stop. | [Deployment](lab_deploy.py), [Compose](../src/compose.rs) |
| Detection | Two local repositories reproduce a single service with a mandatory password and a multi-image build. Verify file and service selection, redaction of client-side secrets, domain, API requests and preserved data after redeploy. | [Git, Docker and Caddy](lab_examples.py), [browser](installed_browser.cjs), [Compose rules](../src/compose.rs) |
| Publication | Instance lists and open buttons use the same address. Check a new tab, port change without restart, busy port, closure, rollback, panel cookie filtering, site and API by IP and HTTPS through `.test`. Both routes recover after a Docker network change and panel restart without container restarts. | [Ports](lab_domains.py), [Compose](lab_examples.py), [browser](installed_browser.cjs), [service menu](controls.cjs) |
| Variables | Replace one password, add and remove a separate key. The running container keeps remaining values and volume. Responses, history and forms omit secrets. | [Container](lab_examples.py), [editor](installed_browser.cjs), [change checks](../src/deploy.rs) |
| Git | Temporary HTTPS repository with real commits. Update one instance, exclude an auto-created neighbor and block creation on pushes to another branch. Check automatic suggestions, manual selection, GitHub and GitLab, duplicate push, limits 0 and 1, revoked secret, stopped instances and independent history. | [Git](lab_git.py), [rules](cases/git_push.rs) |
| HTTPS | Preserve an unrelated listener. Check Caddy, project access by test domain, confirmed panel address change, HTTP-01, TLS-ALPN-01, renewal and failure. | [Routes](lab_domains.py), [domain transition](lab_access.py), [ACME](cases/acme.rs) |
| Alerts | Process Telegram commands in private chat. Check Discord, HTTPS, SMTP with TLS and STARTTLS, threshold and recovery, per-node routes, retries, cancellation and schedules. | [Processing](../src/notify.rs), [SMTP and channels](cases/notify.rs), [agents](cases/fleet.rs) |
| Maintenance | Report mode preserves files. Stale confirmation is rejected. Schedule runs once. After rollback, protect current, previous and three newest releases. | [Cleanup](lab_cleanup.py), [schedule](cases/cleanup.rs) |
| Multiple servers | Panel and agent run in separate processes with their own databases. Check mTLS, invitation replacement and revocation, independent permissions, disconnect, log streaming and reconnect. | [Processes](agent_scenarios.py), [connection and queue](cases/fleet.rs) |
| Server and chart selection | Tests cover aggregate metrics from available readings, pagination, node switching, saved selection, four time ranges and weekly chart gaps. | [Telegram and mTLS](cases/fleet.rs), [keyboard](cases/telegram.rs), [charts](../src/chart.rs), [summary](ui.test.mjs) |
| Group deployment and transfer | Verify observer restrictions, conflict and replay, parameter changes, retained variables, partial failure and source shutdown after rechecking the new release. | [Two mTLS agents](cases/placement.rs), [installed executor](lab_deploy.py), [UI](controls.cjs) |
| Two Ubuntu guests | Extra lab with real Docker, Compose and systemd. Panel and agent run on separate VMs in an isolated network. | [Deployment and transfer](lab_placements.py), [Chromium](lab_fleet_browser.cjs) |
| Update | Upgrade from an earlier test build to the exact CI binary, verify the app PID and roll back only the executable. Check that the current database, changed permissions and revoked credentials survive. Reject stale commands from another build. Separately test automatic rollback after startup failure and agent queue suspension. | [Two builds](lab_upgrade.py), [startup failure](ci_install.sh), [updates](cases/update.rs) |
| Removal | Preview, refusal without confirmation and blocking during deployment or when sharing a volume. In keep mode, check PIDs, restart, volumes and routes. Full cleanup preserves unrelated services, files and images. | [Removal](lab_uninstall.py), [bootstrapper](lab_bootstrap.py) |
| Interface | Desktop and narrow screens, keyboard, appearance, background after signing in again, navigation, forms, logs, rule changes and managing real instances from the UI. | [Isolated browser](browser.cjs), [installed panel](installed_browser.cjs), [handlers](controls.cjs) |

<a id="как-читать-результаты"></a>

## Read results

- Job summaries list the ten slowest scenarios. `arivo-timings-*` artifacts include full `timings.json` data for that job. Times are in seconds. Compare overall run duration and the end of the longest job chain.
- [Python measurements](ci_timing.py) show process time, calls through `Panel.send` and commands through `lab_services.root`. HTTP includes startup and shutdown. Concurrent operations can overlap. CPU excludes child processes. Docker counters come from available event history, including an intentional SIGKILL test. A dash means no measurement.

- `arivo-coverage/production.md` lists `src/*.rs` lines measured by LLVM. Individual `#[cfg(test)]` items are excluded only for the extent of their definitions. Subsequent production lines and functions still count, including Telegram handlers. Generated code and dependencies are excluded. See `report/index.html` and `coverage.lcov` for details.
- In `functions.md`, LLVM entry counters map to named source functions and methods. Each function counts once even with multiple compiled variants. The full CI check fails if a function lacks calls or a matching counter. Invocation alone cannot establish branch coverage.
- `browser-live.md` includes Chromium intervals with responses from a local server. API calls require a verified connection address. Intervals with intercepted responses or unconfirmed connectivity count only in `browser.md`. Both use the same V8 function set, highlighting interface coverage limited to [controlled responses](control_fixture.cjs).
- In a disposable installed environment, [Outline and Headscale](installed_clients.cjs) exercise the browser, API and executor through to an actual service. Verify creation, one-time display and revocation of access, then read the list again. Screenshots and reports omit keys and invitations.
- Count all functions V8 records, including anonymous handlers. Unloaded modules or a mixture of counters from different UI versions fail the check. Reports exclude Node tests and CSS.
- `arivo-ui` and `arivo-installed-ui` contain screenshots of test sessions. `arivo-linux-x86_64` and `arivo-linux-aarch64` contain a normal static executable and SHA-256. These archives exclude the instrumented coverage build.
- In each architecture’s logs, the [load test](load_scenarios.py) reports separate p95 figures for overview, full history and 304 responses. The fixture creates 1,440 points, then opens and closes 100 HTTP subscriptions. The test duration differs from a day of actual use.

<a id="установка-из-опубликованного-релиза"></a>

## Install from a published release

After a tagged build is published, separate disposable runners execute [README commands](public_install.py) over public HTTPS without GitHub authentication. The check compares the installer hash to the signing job and the installed file to the CI binary. Both x86_64 and ARM64 verify both panel launch methods, interface, owner registration and update channel. x86_64 checks the agent separately. Each machine also verifies the removal script’s SHA-256, previews removal and runs it through public curl.

The signing job receives the private Ed25519 key through the `ARIVO_RELEASE_KEY_PEM` secret in the `release` environment. Before packaging, the workflow compares the matching public key with [release.pub](../packaging/release.pub). A mismatch stops publication.

<a id="границы-проверки"></a>

## Scope and limits

Additional IP connectivity is simulated at TCP level. CI leaves external NAT and firewall rules intact. Local test servers stand in for notification providers. Certificates use Pebble and a local Caddy authority. Before publication the HTTPS installation scenario uses a temporary key and loopback server. A synthetic previous build uses the same source with a changed version. [SQLite tests](../src/store.rs) separately cover migration from an old schema. Multi-node update ordering uses real mTLS channels and simulated agent binary replacement.

See the [development guide](../docs/development.md) for unprivileged test commands. Scripts `ci_install.sh`, `coverage_services.sh` and `lab_*.py` manage systemd and can change services, certificates and containers. Use them only on disposable Linux machines.
