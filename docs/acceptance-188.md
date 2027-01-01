# Localization acceptance

<!-- arivo-languages -->
**English** · [Русский](acceptance-188.ru.md)
<!-- /arivo-languages -->

This report follows [issue 188](https://github.com/Rabb1tof/arivo/issues/188). It distinguishes controlled responses, live processes on loopback and installations in isolated guests. All accounts, servers, messages and test keys used for these tests are disposable.

## A. Ownership and compatibility

Use the [source inventory and glossary](localization-inventory.md) for the frozen reference and the definitions of the inspected surfaces.

| Check | Evidence | Result |
|---|---|---|
| Input scope | [Inventory tests](../tests/language_inventory.py) and the frozen tree at `f7b6c8d` | 669 tracked files, 135,963 records and 238 places where wording might affect a decision. These figures include test and technical text. They are separate from translated message counts. |
| Machine values | [Recovery codes](../tests/recovery_code.test.mjs), [deployment fields](../tests/cases/deploy_review.rs), [inbox permissions](../tests/control_scenarios.py) | Chart calculations use numeric scale, deployment changes use field IDs and inbox routing uses the recorded destination. A legacy reader keeps historical labels out of the approval payload. |
| Anonymous and authenticated language | [Account integration tests](../tests/identity_scenarios.py) and [profile controls](../tests/profile_languages.cjs) | Sign-in starts in English. A temporary choice ends at login. Three signed-in users kept independent saved choices. Denied writes and a failed database write preserved the previous choices. |
| In-place changes | [Browser rendering](../tests/language_controls.cjs) and [live sessions](../tests/member_workflows_browser.cjs) | Changing language kept node, route, draft, pending approval and focus. A late response from an earlier session could not replace the new session. |
| Delivery settings | [Channel controls](../tests/channel_languages.cjs) and [channel persistence](../tests/cases/notify.rs) | Draft previews sent no messages. Language-only saves needed no connection secret. A viewer was refused. An operator requiring approval saw no secret in the proposal. |
| Storage compatibility | Local loopback with the signature-verified `v0.18.1-rc.2` binary and the development binary in both directions | SQLite schema version 6, the original channel document, old journal rows, four delivery states and a retried message survived the round trip. A rate limit kept the local test recipient idle. |

## B. A release announcement from detection to delivery

The [worker and transport cases](../tests/cases/release_messages.rs) exercise the production writer, queue and senders with isolated listeners. Telegram, Discord and webhook peers are local HTTP responders. The email fixture negotiates TLS and can decline a message after reading it. No provider account is used.

| Consumer | First prerelease | Next prerelease |
|---|---|---|
| Telegram | Arivo-Vorabversion · 2.1.0-rc.3 | Arivo-Vorabversion · 2.1.0-rc.4 |
| Discord | Arivo prerelease · 2.1.0-rc.3 | Arivo prerelease · 2.1.0-rc.4 |
| Email | Предрелиз Arivo · 2.1.0-rc.3 | Arivo prerelease · 2.1.0-rc.4 |
| Webhook | Arivo-Vorabversion · 2.1.0-rc.3 | Arivo-Vorabversion · 2.1.0-rc.4 |

Only email changed to English between announcements. After the first SMTP rejection, the actual retry retained the Russian plain and HTML content, delivery timestamp, event ID and Message-ID. The webhook kept its JSON fields and delivery key. The 17:47 Europe/Moscow schedule remained in place. A second check for the same version produced no duplicate.

Review found that a delayed catalog notification could show one change while the initial notification for that revision listed two. A regression now verifies that the original count survives a full destination queue. The selected language is resolved when a delivery is actually queued. The 65th overflow case checks that a counter update cannot be mistaken for a new delivery.

The [event display checks](../tests/event_languages.cjs) cover a literal markup-like name, a historical free-text row, a time-zone conversion, open details and untouched read markers. A separate [live panel test](../tests/ui_fixture.py) inserts a synthetic catalog event into its temporary database. The owner and operator read it in different languages. A third account without access could not see it. Reading it in one account left the other account’s unread marker intact.

### Release history

- Compared the 33 previously published tags with 191 entries per language through `v0.18.1-rc.2`. Every historical Russian entry matched the prior source. The build rejects entries above 360 characters, over 24 changes per release, files over 128 KiB, wrong language markers, changed version order and changes to the checked commands. See the [catalog tests](../tests/language_catalogs.py).
- [Packaging tests](../tests/test_ci_workflows.py) independently verify detached signatures and checksums with a temporary key. Both architecture manifests retain their original fields. Simulated publishing checks stable and prerelease flags and links to the exact tag.
- [Reader tests](../tests/cases/release_notes.rs) cover incorrect locale, version, signature, oversized text and missing translations in an offline mirror. Invalid translations leave verified English notes for the same version available. An unmarked historical Russian original is identified separately.
- [Two browser contexts](../tests/release_languages.cjs) switched languages in the history and in the update confirmation. No switch triggered an installation, check, approval or channel change. The [live browser](../tests/browser.cjs) also read every embedded release while switching between German, English and Russian. The oldest and newest historical entries retained their order. [Fleet scenarios](../tests/cases/fleet.rs) checked agent pins, a slow remote and resumption after an agent failure.

### Offline guest verification

The [native upgrade fixture](../tests/lab_upgrade.py) used a fresh x86_64 Ubuntu 24.04 guest without a network adapter. Both local test builds identified the same data format. The predecessor had the synthetic version `0.18.1-0.ci`. The development build still had the package version `0.18.1-rc.2`. A disposable signing key and a private file mirror were used.

The installer selected a free port without taking over a busy one. The owner selected Russian and the test webhook used German. It had no routes. An explicit prerelease selection required separate consent. The newly installed history matched the checked offer in English, Russian and German. The test app retained its process ID. After a supported rollback, both language choices, changed settings, the reduced role, the key revocation and the schedule deletion survived. The second app created after the original snapshot also survived.

The [older updater assertions](../tests/lab_published_upgrade.py) check the legacy English notes. Separate disposable guests ran the published x86_64 versions `0.3.3` and `0.14.0-rc.1`. Before installation the signature, version, architecture, size, archive digest and executable digest were verified. Each old updater checked the new signed offer and returned the full seven-entry English description in its API response. These checks stopped before installing the offer. The hosted upgrade matrix tests the full transitions separately.

At `edf7569` the development build with the installed histories and first localized screens measured 12,603,710 bytes for the compressed x86_64 archive and 27,451,952 bytes for its executable. On this build the [HTTP lifecycle test](../tests/load_scenarios.py) completed 100 SSE connections and closed them with no file descriptor growth. Final artifact sizes and measurements depend on the complete product catalogs.

## C. Panel

### In-place changes

The browser formats dates, quantities, percentages, lists and relative times with its built-in Intl data. The [formatting tests](../tests/ui.test.mjs) cover missing counters and civil dates including leap day. Calendar deadlines stay on their original day in every time zone. Log lines, file names, timestamps used in requests and Git references keep their original values. A scheduled time of `17:47` in `Europe/Moscow` still reached the server as the same time and zone after a language change.

| Surface | Examples and checks |
|---|---|
| Navigation and profile | [Account controls](../tests/profile_languages.cjs) and [sign-in](../tests/browser.cjs) covered a new owner, keyboard controls, session changes and the per-user selection. [Channel tests](../tests/channel_languages.cjs) checked the distinction between the panel language and recipient language. |
| Charts and search | [Formatting](../web/format.js) distinguishes binary byte units from decimal network limits. Names support locale-aware comparison while preserving the original ID. [Sorting checks](../tests/service_sort.cjs) keep focus on the active control during refresh. |
| Services, Docker and logs | [State tests](../tests/docker-state.test.mjs) cover unknown and failed health states. Exit 137 alone does not establish an out-of-memory event. [Docker controls](../tests/docker_browser.cjs) exercise fixed IDs and a changed source. A log export kept the same raw bytes across languages. |
| Recovery and approvals | [Legacy records](../tests/recovery_code.test.mjs) keep unfamiliar warning text visible. [Deployment review](../tests/cases/deploy_review.rs) checks field IDs. [Server diagnostics](../tests/diagnostics_browser.cjs) distinguish a failed operation from an uncertain result. Switching languages while a request was outstanding did not submit it again. |
| Schedules and cleanup | [Automation](../tests/automation_regression.cjs) and [cleanup](../tests/cleanup_controls.cjs) check retention, scope and confirmation. A changed scope still requires review. |
| System packages | [Simulated update failure](../tests/package_languages.cjs) checked the confirmation, one submitted request, held packages and an error containing markup. The SSH port warning remained visible in all three languages. |
| Application dependencies | [Update preview](../tests/dependency_update_browser.cjs) changes the language in an open dialog. The selected Git ref, file, component and versions stay in place without another plan request. The original approval still rejects a changed head. [Branch selection](../tests/dependency_edit_browser.cjs) checks the selected versions, a separate write confirmation and narrow-screen operation. |

The dependency, package and branch tests intercept service calls with synthetic data. They exercise real browser rendering and request payloads. They do not publish branches, install packages or contact customer services. Chromium on Linux and Windows and WebKit on Windows exercised the updated dependency preview. With a 320-pixel viewport and doubled text the test measures the document and the dialog separately and checks that the confirmation receives pointer input. The Linux font exposed additional overflow during review. The field layout and action labels now wrap in this case.

### SSH

The [protection controls](../tests/ssh_protection_browser.cjs) simulate a server listening on port `2205` with a Fail2ban service name that resolves to `22`. The risk warning, active port, rule port and suggested configuration remain distinct in all three languages. An unknown or ambiguous listener has no single-port suggestion. Changing language sends no ban, rule update or subscription request. The bell retains an open remote server draft while the local server remains selected. The [clock test](../tests/ui.test.mjs) verifies that an expiration reported in server time with no zone never shifts to the browser’s local clock.

The [terminal controls](../tests/ssh_admin_browser.cjs) use a synthetic stream with Cyrillic and German text. Switching languages while connected kept one session, the same input and the original transcript. The language changes sent no terminal input. The first subsequent keystroke arrived unchanged. Arivo uses both [xterm.js 6.0 localization hooks](https://github.com/xtermjs/xterm.js/blob/6.0.0/typings/xterm.d.ts#L576-L590) for the input name and long-output announcement. The terminal program and shell control their own output. No vendor asset was edited.

Chromium generated a key and downloaded the private file in the test context. [OpenSSH compatibility](../tests/ssh-keygen.test.mjs) checks the public line against the stock client. The tested Windows WebKit build returned `NotSupportedError` for Ed25519 generation. The alternative path displayed the localized explanation and accepted a disposable public `.pub` file. The file picker and download UI follow the browser and operating system.

[SSH configuration](../tests/ssh_admin_browser.cjs) tests switching languages with the network acknowledgment selected and the separate backup-session acknowledgment clear. The numeric port, plan count and administrator remain fixed. A missing consent warning translates while visible. The test also checks the disabled save button, the decreasing rollback timer and the alternate client port. Neither the language switch nor the keyboard interaction applies a change.

The [invitation scenario](../tests/ssh_identity_controls.cjs) starts in an owner tab with a saved Russian preference. A one-time link in the same tab opens in English. A temporary language change sends no account update and preserves the public key and fingerprint. The server sees one inspection and one submission without a session cookie or authorization header. A separate owner action is still required.

[SSH assignments](../tests/ssh_bulk_controls.cjs) hold the first simulated response while the owner switches languages and then stops after the current key. One revocation request was sent for two selected keys. Additional cases cover lost responses confirmed by readback, indeterminate outcomes, navigation and closing the report. In the [key and Linux account dialogs](../tests/ssh_admin_browser.cjs), language changes preserve the key plan, IPv4 and IPv6 limits, unchecked permanent access and recovery confirmations, and a password mismatch without applying the change.

### Linux accounts and team permissions

The [Linux directory](../tests/linux_browser.cjs) uses a controlled directory for user and group changes. The test switched languages with a reserved account name and a draft containing Cyrillic and German text. Group, shell, name and description stayed unchanged. Invalid deletion consent remained invalid without a new preview or mutation. Both the Linux directory and the group view passed the layout matrix in Chromium and WebKit.

The [team scenario](../tests/team_browser.cjs) uses two real sessions of the disposable panel. A denied operation retained the same project and instance in all three languages. Removing the group ended the affected member session only on confirmation. Removing the member disclosed that Linux files and SSH keys would remain. Separate fixture reviews of the member, group and permissions dialogs covered 216 narrow, wide, rotated and enlarged layouts in Chromium and WebKit. The primary button in each case received focus and passed a pointer hit test without being pressed. One preview per dialog was sufficient for the three languages.

### Delegated operations

The [permission form](../tests/access_refresh_controls.cjs) retained the existing key version, expiration field and unchecked extension to new operations. The example copied to the simulated clipboard contained only the address and a literal placeholder in every language. [Delegation on a running panel](../tests/delegation_browser.cjs) covered a diagnostic preview with log access off, an unchanged deadline in local time, a changed draft requiring new review, restricted HTTP and MCP calls and revocation. Switching the language of [pending approvals](../tests/operations_review_controls.cjs) preserved operation IDs and the actual source and destination for a parallel launch and source stop. A single restart with an unconfirmed outcome remained unconfirmed.

### Firewall and port binding

The [UFW fixture](../tests/ports.cjs) tests IPv4 and IPv6, a Docker listener, explicit temporary access, rollback, read-only nodes and a nested address dialog. Language changes preserved values, disabled consent and the parent form. Skipping and ending a session made no changes. A delayed preview could not outlive the session. The [removal test](../tests/instance_removal.cjs) changes eight individual fields, including a configured binding masked by the observed local port. Each mismatch stops the action before a catalog update or removal. Changing only the language preserves the reviewed public UDP binding and the explicit choice to keep data.

### Domains and DNS

In the [panel domain handoff](../tests/domain_languages.cjs), the user entered `BÜCHER.test` and the checked URL used the ASCII host `xn--bcher-kva.test`. Language changes preserved the destination, domain draft, proxy examples and certificate warning. A delayed handoff result could not replace a newer draft or cross a session boundary. The [DNS comparison](../tests/first_step_dns.cjs) switched languages without submitting another request. It preserved the local IP comparison, proxy choice, literal `@` name and exact IP clipboard value. [Domain removal](../tests/domain_detach.cjs) retained the chosen successor and alias order. The three domain pages and two dialogs passed 360 layout checks across both engines.

### Proxies and request logs

[Proxy review](../tests/proxy.cjs) covers a Caddy to Traefik switch with an expanded certificate section. Server names, expiration, TCP 80, 150-second rollback and the unchecked confirmation stayed in place. The downloaded fixture certificate matched the page’s bytes and the temporary URL expired. The SNI editor kept the chosen instance, port and unmodified input. No browser sent an extra switch request.

[Request history](../tests/operations_review_controls.cjs) groups interface assets separately from a path with the same spelling as a localized category. A language change kept the request index, port and exact synthetic User-Agent string. The dialog requires distinct acknowledgments to discard saved header strings and to clear history. Switching the action invalidates prior consent. The tests also check that the checkboxes are at least 20 CSS pixels in both dimensions with doubled text.

### Git and image registries

The [account flow](../tests/account_browser.cjs) uses controlled provider responses. It keeps an unchecked save option, the verified public key link, a masked field, repository search text and the selected page across all three languages. It submits only the chosen connection and keeps the selected branch. A search for the translated private badge no longer matches an unrelated name. [Provider links](../tests/source_links.test.mjs) keep installation prefixes, explicit ports and exact read permissions. No external provider account was used.

A delayed connection list replaced a newly opened account dialog in both browser engines. The [regression](../tests/connection_usage.cjs) covers both a different dialog and session end. The list is now discarded in both cases. The integrations page and six dialogs passed 504 layout checks across both engines after correcting narrow, enlarged text. The check and save buttons received keyboard focus and remained reachable by pointer. Linux Chromium also exercised replacement review at 320 pixels with doubled text.

### Launch preparation and recovery advice

[Application sources](../tests/source_controls.cjs) preserve the invalid path and update its validation message, retain file selection and keep the confirmed inline YAML preview. Switching languages triggers no additional directory listing, preview or deployment. [Package checks](../tests/deploy_tools_browser.cjs) leave the project draft intact during a dpkg block. The [bot profile](../tests/personal_browser.cjs) keeps the chosen detection result and exact build and startup commands. A separate Compose check switched languages around a generated test value, kept visibility and button labels consistent and preserved ports 8080 and 8443 without grouping.

[Launch impact](../tests/launch_impact.cjs) distinguishes a partially checked snapshot from verified recovery. A guide discloses downtime and possible data loss without scheduling a restore. A blocked launch remains blocked and hidden values stay out of the review, even with an unfamiliar field caption. An unsubmitted variable edit retains its masked value. Undo clears the value and resets the reveal action. Three source selections passed 216 layout checks in Chromium and WebKit after correcting the source grid and saved domain selector at 320 pixels. Three dialogs for package planning, launch review and recovery advice passed another 216 checks after fixing the width of the project details and review dialog. The integrations and deployment services in these cases use controlled replies.

### Deployment editor, direct access and first sign-in

[Editor controls](../tests/source_controls.cjs) delay the Git and preview replies while changing the language. The check runs once. The deploy action stays disabled until the reply and becomes an explicit confirmation after preview. An edit clears the previous approval. [Prerequisite checks](../tests/deploy_tools_browser.cjs) retain a draft after a rejected component check. [Direct access](../tests/proxy.cjs) preserves the proposed port, HTTP and UFW warnings and startup state without repeating port checks or publishing. A changed instance state still requires another review.

[First use](../tests/first_step_dns.cjs) verifies the exact local address, SSH tunnel command, release identity and copy result. A language change neither checks a domain nor issues credentials. Four editor variants, four first-use cards and two dialogs passed 720 layout checks across both engines after correcting wrapped actions and the narrow dialog grid. Button focus and pointer checks were repeated in the local access and publication dialogs. All provider, DNS, binding and deployment replies in these controlled scenarios are synthetic.

### Projects, placement and deletion

[Instance removal](../tests/instance_removal.cjs) requires an explicit keep or delete choice. It preserves that choice during a language change, distinguishes the last instance from one with siblings, and checks raw bindings. Removing a sibling while the dialog is open invalidates the plan before any catalog or deletion request. The test also checks the recovery message in another language. The [deployment review](../tests/deployment_review_controls.cjs) checks the selected destination, independent copy and data consent, the external proxy confirmation and a one-time Git webhook response. Changing the language sends no placement or stop request. An ambiguous stop stays on the reconciliation path in [placement controls](../tests/backup_placement_controls.cjs).

Four pages and four dialogs passed 576 layout checks in both browser engines. An initial CSS change passed in isolation and failed when loaded before the regular project grid. A regression now checks the actual width of instance names at 768 pixels with enlarged text. At 320 pixels the test checks the placement list, removal choices and dialog boundaries. Keyboard focus and pointer access were checked without submitting any live removal or transfer.

### Signed template descriptions

The panel adds keys at the read boundary for six categories, 24 descriptions and 23 existing notices. It checks each field against the embedded source for the same ID. A changed notice, unrecognized entry or custom name remains intact. [Catalog tests](../tests/cases/templates.rs) compare every other field with the original on all three locales. [Disposable-key signing](../tests/catalog_sign.sh) verified the embedded document signatures and digests for both packages again after rendering the German view.

[Account isolation](../tests/identity_scenarios.py) exercised a Russian owner, German viewer restricted to Gitea and an English machine client on one running panel. The catalog hash and filtered configuration were identical. [Network permissions](../tests/network_permissions.py) used a real loopback agent with a simulated executor to check HTTP and MCP grants. No live server was modified.

[Catalog and setup](../tests/browser.cjs) preserve the category key, typed search and selected card when the language changes. The test checks a German description, Russian search aliases, the client port, generated value and publication choice. There is no new catalog read or deployment. [Template controls](../tests/template_controls.cjs) render an unrecognized notice as literal original text. [DNS](../tests/network_templates_browser.cjs) uses the reported TCP and UDP flags. It keeps the blocked interface, input addresses and consent through a language change and clears consent when the interface changes. [Personal templates](../tests/personal_browser.cjs) retain a custom name and prevent a late details response from replacing an account dialog.

[Catalog review](../tests/catalog_browser.cjs) keeps the active revision, proposed hash, selected major-version confirmation and unmodified mount list. A changed input blocked application in a separate simulated check. Recalculating the plan kept the edited input and cleared the old consent. The Windows layout exercise covered all 24 setup forms, three languages, six viewport sizes, two text sizes and two engines, for 1,728 combinations. Both engines reported zero missing-message diagnostics. All launches, private DNS checks and catalog publication actions in the browser fixture use controlled responses.

### Backup storage, recovery and migration

[Temporary recovery under basic permissions](../tests/basic_launch.cjs) remains available. When keeping the test instance requires an additional grant, the dialog explains that permission separately from a network template restriction or a missing executor reply. [Restricted readers](../tests/delegation_browser.cjs) see the English default and no storage, capture or restore action.

[Backup controls](../tests/backup_placement_controls.cjs) cover an in-flight storage change with the dialog switching languages, a changed running state, a changed release and an explicit refusal. Each requires fresh review. The pending copy display changes language without another operation. The browser recorded one creation request and one subsequent verification request. A failed verification retries only the pinned snapshot. Unconfirmed outcomes, index errors and cleanup retries retain separate recovery paths.

[Data migration](../tests/migration_browser.cjs) preserves consent to transfer data and pause the source while the separate parallel-execution checkbox stays unchecked. Changing the mode produces a new review with no carried-over consent. The checklist, server, loopback address, instance name and request IDs use the original data. Controlled tests covered the backup page and eight dialogs in 648 layout combinations. Seven dialogs also passed keyboard focus and pointer checks in both engines. These UI fixtures do not move production data.

The Linux browser run plus the basic-launch, backup-placement and launch-impact tests exercised all 78 V8 entries in `backups.js` and all 34 in `migration.js`. The 13 verified live intervals by themselves reached 8 and 0 entries respectively. The other 15 intervals used controlled replies. There were no unverified transport intervals. A function hit does not establish that every branch ran.

### Browser coverage through reloads

In a paired run on the identical JavaScript from `46774ec`, nine controlled suites reported 1,051 unique functions before and 1,532 after saving coverage before full page reloads. All 1,051 original hits remained present. The additional 481 entries were previously lost across navigations. The comparison used the same application source and 51 passing browser checks. The change adds collection points in eight test files without changing any behavior assertion, source inclusion or coverage threshold. The undisturbed deployment review suite returned the same 777 entries in both runs.

### Errors during a language change

[Browser message tests](../tests/language_controls.cjs) compare a simulated HTTP 409 with structured status but no displayable reason, a literal external reason containing markup and a malformed deployment review. English and German show different fallback messages in the same alert. The raw external reason, error code, HTTP status and unknown-outcome flag remain unchanged, and no request is repeated. The comparison of 45 JavaScript modules checked 581 operation and handler calls by name, argument count and first argument. It found no lost message keys. This static check complements the real and controlled browser tests.

### Slow sign-in and public fallback

[Session tests](../tests/session_controls.cjs) hold back the first list of servers. The signed-in page used to go blank. It now shows `Подключение к Arivo…` for a Russian account, then `Connecting to Arivo…` on the public page while sign-out is pending. The old project form, server selection and modal content disappear before the public response. This test ran on Chromium and WebKit.

At this stage each browser catalog has 6,050 panel messages and 26 shared messages. A comparison of command flags, file names, environment variables and standard system paths in these translations found no discrepancies. The review also covered tagged HTML, text assignments, attributes and CSS. Product names, log levels, shell commands, SSH key examples, keyboard shortcuts, sample hostnames and search aliases keep their original spelling. The HTML before scripts run and the retry page when the English bundle cannot load use a small English fallback. The controls become localized as soon as the bundle is available. The [compatibility adapter](../web/legacy.js) retains exact matches for older replies. The browser checks alone do not establish coverage of server-generated messages or stored evidence.

### Instrumented Linux builds

The installation copy of the coverage binary reached 67,360,072 bytes at `f917c6b`. The next local check with the updated connection status and six additional third-party libraries compiled for size measured 65,439,560 bytes. The cap remains 67,108,864 bytes. [The build](../tests/coverage.sh) keeps the workspace instrumented in the debug profile. [The installation check](../tests/coverage_copy.sh) compares all three live LLVM sections before and after preparation. The 2,000-profile probe, the three [Rust language tests](../tests/cases/language.rs) and a merge and readback of their profiles passed. This was a targeted check. The complete coverage gate still requires every CI suite.

The [workflow test](../tests/test_ci_workflows.py) requires a list of individual locked dependencies. Four isolated negative checks substituted a wildcard, the package itself, a duplicate and a nonexistent library. All four failed as expected. The change leaves the release build flags intact.

### Compressed download after panel changes

The local Linux x86_64 musl release-profile build of `15877d9` measured 27,722,416 bytes. With the [packaging flags](../packaging/package.sh), its gzip archive measured 12,867,695 bytes, up 964,745 bytes from the published `v0.18.1-rc.2` archive. This comparison includes all work since that tag. Decompression reproduced the executable byte for byte. The build still used the old package version, and this measurement describes a development snapshot.

## C. Server and machine clients

### Language for one request

[The public contract](automation.md) uses one `X-Arivo-Language` tag. A machine client without that header starts in English. A panel tab sends its current selection, with a separate temporary choice for public SSH invitations. Earlier clients with authenticated panel sessions and no header use the account preference. Choosing a response language does not write that preference.

[Account scenarios](../tests/identity_scenarios.py) checked simultaneous requests to a running panel with one owner, one viewer and a restricted API key. Both HTTP and MCP returned the same single permitted template, unchanged hash, settings and targets, in three languages. A separate local check made nine requests with different language headers on one HTTP connection. Two headers, comma-separated tags, an oversized tag and an unsupported value selected English. With no header, the account still used Russian. [The task test](../tests/cases/language.rs) checks yields, nested scopes and an independent spawned worker. [SSH invitation tests](../tests/ssh_identity_controls.cjs) observed the English then Russian headers on the public requests, without session credentials.

### Denied requests and compatibility

[API scenarios](../tests/http_scenarios.py) check the same missing tab cookie in English, Russian and German. The response remains HTTP 401 with one stable presentation key. Localized text never selects the security journal reason or recovery action. [Browser controls](../tests/language_controls.cjs) simulate an open HTTP 409 error with a typed cause, an unknown outcome and a recovery code. A language change reformats the cause in place. A plain message that looks like markup stays literal. [Rust tests](../src/problem.rs) check that adding a public explanation over a private cause or truncating the displayed text prevents disclosure of the internal presentation data.

### Executor, agent and replay

[Operation tests](../tests/cases/node_operations.rs) deliver one structured refusal over a controlled Unix socket. Two overlapping readers and a third reader on a reopened node see English, German and Russian reasons, with one command and one error record. Unknown outcomes and unkeyed text retain the old handling. The [agent frame](../proto/agent.proto) keeps the plain text and recovery code and adds optional presentation data. [Protocol checks](../src/fleet.rs) accept a complete known message and keep the original text for an oversized field. No presentation string selects a recovery hint.

[Agent scenarios](../tests/agent_scenarios.py) use a live loopback connection with management disabled. Three languages return the same refusal for a prohibited command. [Background proxy tests](../tests/http_scenarios.py) verify the original request ID, error and failed state in all three languages when the executor is absent. [Controlled browser tests](../tests/proxy.cjs) also cover a lost response, an older tab and a server rollback. The open failure notice changes language without another switch request.

### Scheduled backup admission

[Scheduler tests](../tests/cases/schedule_guards.rs) distinguish a refusal before work starts, an ambiguous outcome and another error that happens to say the node is busy. A coded refusal allowed a fresh attempt inside the existing window after checking the job again. The lookalike produced one failed operation. A matching unclassified reply from an older executor remains supported at the transport boundary. [Message tests](../src/problem.rs) cover all four admission codes in three languages, hidden causes, malformed metadata and legacy answers. The [backup refresh](../tests/cases/backup_retention.rs) and [network timeout](../tests/cases/netchange.rs) checks cover actual file lock contention.

### Scheduled backup outcomes

[The scheduler](../src/jobs.rs) uses separate causes for an expired window, a pause, changed approval and a recreated instance. A peer can report the closed window but cannot revoke the local schedule's approval by supplying its warning text or presentation key. [The regression](../tests/cases/schedule_guards.rs) checks the stored record, the next occurrence, the existing target and the lack of another executor connection. The [mTLS scenario](../tests/automation_scenarios.py) loses the executor reply after the remote operation. A single capture reached the controlled executor. English, Russian and German reads retain the same unknown outcome. [Browser controls](../tests/automation_regression.cjs) preserve the user-entered title and a disabled run button while the warning changes language.

### Operation titles and permissions

All 204 registered operations retain the same scope, name, zone and required right as the earlier registry. Their original Russian titles are unchanged. [The HTTP and MCP checks](../tests/control_scenarios.py) compare every operation title to each catalog. They compare the remaining contract across languages after removing only textual summaries and descriptions. English submission, German status and Russian rejection of one cleanup proposal kept the same ID. The next English read returned that rejection. Changing the language while [reviewing API permissions](../tests/access_refresh_controls.cjs) left the new operation unchecked, the name constant and the expiration unchanged. A [logging proposal](../tests/operations_review_controls.cjs) still showed the same 128 domains and decision target. Both browser tests use controlled responses.

### Discovery and JSON-RPC

The 122 human-readable messages in [API discovery](../src/protocol.rs) cover input descriptions, responses, tool listings, initialization and errors. The test fetches the complete OpenAPI document over HTTP and through the MCP resource for each language. The two representations agree. Unknown methods still return `-32601`, invalid parameters `-32602` and malformed JSON-RPC requests `-32600`. [A direct publication check](../tests/automation_scenarios.py) verifies the restart warning, the required configuration and the exact running state. It uses a controlled executor.

### Sign-in and account changes

The [HTTP sign-in tests](../tests/http_scenarios.py) verify identical public failures for a nonexistent account and a wrong password, with the same status, message and empty argument object within each language. English applies after first setup. Replacing an expired activation code and recovering an existing owner have different instructions. Only the latter includes `--recover`. The rejected code does not appear in the error. The [live browser](../tests/browser.cjs) switches languages around an invalid activation and preserves the form. It also checks the generated name of a passkey alongside a user-defined label and the original key IDs.

### Localized audit records

New sign-in, owner authentication and API key events carry explicit presentation identities. The [event store](../src/store.rs) saves the original English record and its optional metadata together. A failed insert into the metadata table rolled back the event. Reopening the database preserved earlier data. Old text and genuine external output remain visible as originals. Replacing a method or reason clears any older label. Observed events receive no identity from the caller.

[Security history](../tests/http_scenarios.py) returns viewer-specific strings under `display` while the original message, reason, method, peer, actor, time, sequence and outcome stay unchanged. Search accepts translated terms and the original evidence. A controlled 320-pixel Chromium and WebKit check used the same entry in three languages, retained an open original and made one request. The live browser also filters the translated sign-in title, opens the account picker and compares the same entry and its source.

### Membership changes

[The team tests](../tests/identity_scenarios.py) blocked insertion of the label for a group deletion. Neither of the two active sessions was revoked, the pending operation survived and the group remained in place. The error hid the database fixture text. After the simulated failure was removed, the previously reviewed plan could be confirmed in another language. The two sessions ended and the pending operation was cancelled. A separate test checks the durable member and group history in three languages after revocation. Role identifiers and user-entered names stay intact. Invitation values, passwords and session tokens are excluded.

### Incoming HTTP history

The origin and response status distinguish an upstream denial from a panel decision. [Journal scenarios](../tests/maintenance_scenarios.py) check the same recorded request in three languages. Switching from an owner to a restricted reader does not expose a raw User-Agent. After recognition is disabled, no translated device or client claim remains. The [controlled dialog](../tests/operations_review_controls.cjs) keeps the IP mask, port and request index, with no reread or write while switching languages. Three local Caddy and Traefik checks ran with the pinned test executables. The [Caddy fixture](../src/proxy_requests.rs) checks the loopback upstream and that the disallowed query marker and credentials do not enter the log. The configured proxy's wire vocabulary is unchanged.

[Log rotation](../src/proxy_spool.rs) reports obsolete Traefik settings and the current file problem independently. The 15-batch fixture crosses the file limit and checks the exact pair of warnings, empty exposed records, missing count and bounded disk usage. [A rollback failure](../tests/cases/request_journal.rs) keeps the previous proxy policy and a translatable warning. Unrecognized provider errors use a fixed safe next step. The 66 maintenance scenarios, three pinned proxy checks and two browser engines passed. At this checkpoint the local instrumented installer copy measured 65,694,288 bytes against the unchanged 67,108,864-byte limit.

### Network validation

A syntax-tree inventory located 367 fixed messages in the network, proxy and certificate checks. The update reuses three existing translations and adds 343 entries. [Route checks](../src/bindings.rs) keep the original mapping when a review no longer matches. [Network rollback](../tests/cases/netchange.rs) checks that a blocked operation still makes no changes. [Certificate tests](../tests/cases/acme.rs) reject private addresses before creating files and separately exercise renewal and conflicts against a local Pebble server. The first targeted run found one assertion tied to Russian wording. The revised test checks English, Russian and German. The repeated run passed 109 Rust tests plus separate Caddy, Traefik and local ACME checks and 37 HTTP scenarios.

[The journal test](../src/trace.rs) permits reviewed, fixed public reasons and rejects arbitrary arguments. The restricted message does not enter the stored metadata. A controlled Chromium and WebKit test searched for the translated route warning, retained the open original and made only one request.

### SSH and Linux accounts

[SSH setting checks](../src/ssh_config/tests.rs) compare the English default with explicit Russian and German output and check the number of commands. [Linux account errors](../src/problem.rs) keep the refusal code separate from the translated explanation. The receiver associates each recovery code only with its approved explanations. The checks include invalid pairings, name collisions, existing accounts and recovery.

The repeated run passed 94 Rust tests, four HTTPS identity scenarios and all 17 agent scenarios. The live Fail2ban test excluded from the regular run passed separately in an offline Ubuntu 24.04 guest. It exercised the CLI, rule status and recovery with a temporary configuration in a separate network namespace. The guest was removed.

### Server operations, service management and cleanup

The review found that [monitoring](../src/observation.rs) used a Russian phrase to decide whether a probe was skipped. A typed refusal marks an unmeasured interval in English, Russian and German. Identical words from a different failure still count as a failed probe. [Cleanup checks](../tests/cases/cleanup.rs) preserve the instance name and release ID as a directory error crosses the executor boundary. A competing rule change cannot save a policy during deletion.

After correcting two Russian-only assertions, all 149 selected Rust tests, 11 insights scenarios and 37 HTTP scenarios passed. A controlled audit view in Chromium and WebKit kept the original entry open and found the translated restart refusal with one data request. The independent [service lab](../tests/lab_services.py) also checks the fixed journal identifier. The lab runs under the system test suite.

### Deployment checks and recovery

The first run identified five tests that expected Russian output. The updated checks use the reason key, the English default and explicit language choices. A [failed SQLite save](../tests/cases/recovery.rs) after an executor commit keeps its original diagnostic in the local error chain. It sends only a reviewed explanation and instructions to reconcile. The [outer error test](../src/problem.rs) wraps that explanation again to check that no hidden cause or metadata escapes. The [Git conflict test](../tests/cases/git_push.rs) leaves the sibling untouched. [Lifecycle checks](../tests/cases/lifecycle.rs) verify stale containers, a stopped service, recovery and direct publication.

The repeated run passed 121 Rust tests, 37 HTTP scenarios and both direct publication scenarios with an isolated executor. The original filter for the last two selected no cases. They ran explicitly under the corrected filter.

### Remote log refusals

The [mTLS log scenario](../tests/cases/fleet.rs) reproduced a missing localized explanation at end of stream. The agent now attaches a fixed message ID only to a complete error. The hub validates it against this build and formats the result per subscription. Unknown keys, raw log text and older string-only frames keep their original content. Three subscriptions to the same missing service received English, Russian and German independently and released their slots.

In Chromium and WebKit, [Compose source selection](../tests/source_logs.cjs) switched languages without changing the displayed lines or opening another stream. The [system journal](../tests/journal_controls.cjs) preserved the gap warning and exported the unfiltered original. Seven Rust tests and 67 JavaScript tests passed. A combined run after reviewing the deployment, disk and lab assertions passed 151 Rust tests, 17 agent scenarios, 37 HTTP scenarios and both direct publication cases.

### Background operation results

A persisted [project receipt](../src/node.rs) returned only the first rendered text. The reader now uses validated public presentation fields for the current viewer. [A database replay test](../tests/cases/node_operations.rs) keeps unclassified legacy messages intact, rejects invalid arguments and does not expose private fields or turn an unknown outcome into a failure. The [progress list](../src/tasks.rs) cannot attach an untruncated message through metadata when the visible string is clipped.

Twenty Rust tests, 67 JavaScript tests, 37 HTTP scenarios and 43 control scenarios passed. A separate Linux process test used two independent client sessions, confirmed rejection of an unauthenticated request and read the same failure in all three languages after restarting the service. The task index did not change. [The browser scenario](../tests/lifecycle.cjs) counted writes and receipt reads during a live language switch. A WebKit run of the adjacent removal case timed out while changing servers. Two standalone repetitions and two combined runs passed in both Chromium and WebKit with the original timeout.

### Build reports and downloadable logs

The [build log](../src/download.rs) stores a status, start time and truncation flag before the redacted process output. An authorized export localizes its header, error and omission warning at read time. Older text logs pass through unchanged. The new snapshot contains no command arguments or environment in its header. A long report kept its diagnostic and latest complete lines within the existing row and compressed-size limits. A translated explanation alone cannot advertise a downloadable build log.

The first mTLS check showed that the general system journal had lost the requested language. The [agent test](../tests/cases/fleet.rs) now checks the general export and the narrower service export in all three languages. Controller rights are still required for the first. The repeated run passed 42 Rust tests, 67 JavaScript tests, 37 HTTP scenarios and 17 agent scenarios. In Chromium and WebKit, changing language between two [source downloads](../tests/source_logs.cjs) kept the original export language for both requests. The browser test uses a fixture. The command capture and archive checks use local processes and real gzip data.

### Backups and migration

The [restic parser](../src/backup_catalog.rs) previously matched a Russian error prefix. It now distinguishes byte and record limits from other invalid responses while decoding the provider’s list. Partial lists cannot authorize deletion. The checks include malformed data, duplicate IDs, wrong owners and an oversize input. [The retention test](../tests/cases/backup_retention.rs) rejects a sixth test instance in all three languages and checks that the previous verification remains valid. Changes to a backup destination, release or running state still require fresh approval. Repeated state checks do not start a copy.

Two assertions tied to Russian wording were corrected. The repeated run used restic 0.16.4 and passed 85 Rust tests. The remaining [provider test](../tests/backup_providers.py) ran separately with a local S3 emulator over HTTPS and an isolated SFTP server. Both repositories restored their contents after removal of the local index. The test suite also exercised three automation cases and one agent migration case. In Chromium and WebKit, [controlled backup and placement scenarios](../tests/backup_placement_controls.cjs) checked unknown outcomes, verification without a second copy, old agents, delayed replies and moves with a confirmed destination.

### Applications, dependencies and catalog checks

The [Git and registry checks](../src/connections.rs) return fixed reasons instead of diagnostics containing addresses or credentials. Only the local temporary registry error type triggers the bounded pull retry. A reply received from another process cannot recreate it through presentation data. An initial assertion for oversized catalog downloads exposed another issue. Both the catalog and the release list used the same size warning. [Download scenarios](../src/recipes.rs) now distinguish them, exercise HTTP 403 and 429 in all three languages, check that protected error bodies stay private and verify the number of requests.

The repeated run passed 86 Rust tests. Two additional tests ran separately with a [disposable catalog signature](../tests/catalog_sign.sh) and Docker Compose configuration validation for all rendered templates. This test did not start containers. Four catalog automation tests, seven selected API and agent cases and 67 JavaScript tests passed. The [connection fixture](../tests/connection_usage.cjs) covered a partial reply, refusal and retry on two nodes in Chromium and WebKit.

### Maintenance, approval checks and agent registration

[Package state](../src/software.rs) now uses an explicit update cache status. Old scan results without that field recognize only the precise legacy warning. A warning that merely contains the same words cannot change the status. The tests cover retained records, different language choices, an unrecognized warning and a current cache with an unrelated message. A controlled 320-pixel Chromium and WebKit check retained the search and original warning while switching the new explanation without rereading the server.

The first run included a stale assertion for an expired agent invitation. The [updated agent checks](../tests/agent_scenarios.py) exercise a refused connection, a TLS error, an expired or malformed invitation, and registration following those failures. [Agent unit tests](../tests/cases/fleet.rs) compare the three languages, check that the local tunnel and public IP guidance correspond to the right server, and exclude the invitation and certificate data. The repeated run passed 143 Rust tests, 67 JavaScript tests, 17 agent, 66 maintenance and 43 control scenarios.

### Channel setup and rejection messages

[Destination edits](../src/notify_language.rs) return structured validation failures and record language changes in the same transaction. The old revision cannot change a different recipient or send a test. Three readers saw the same committed change in their own language. [Queue checks](../src/notify.rs) still refuse an extra retry at 64 waiting messages. A failed HTTPS check kept the exact public reason, actor and target without command input.

After fixing a test representation and an outdated assertion, 66 Rust tests, 67 JavaScript tests, 37 HTTP and three inbox scenarios passed. The browser fixtures for [channel settings](../tests/channel_languages.cjs) and [event history](../tests/event_languages.cjs) passed in Chromium and WebKit. The network tests use disposable local providers. This checkpoint covers validation and history, with message composition covered separately.

### Installation and rollback

[Update checks](../tests/cases/update.rs) keep incompatible data formats, incomplete replacements and missing recovery files distinct. The language-aware explanation is separate from rollback eligibility. [Two browser contexts](../tests/release_languages.cjs) showed the same blocked rollback in different languages while keeping the open history and selected servers unchanged. No confirmation or check request ran when switching languages.

There were 121 passing Rust tests and a separate successful storage provider run. The JavaScript suite passed 67 tests. The HTTP suite passed 37 scenarios and four owner and prerelease checks passed. In an offline Ubuntu 24.04 guest, a previously published 0.14.0-rc.1 executable was placed in the previous-version directory with no compatibility receipt. The installed CLI reported the reason in English and the panel returned explanations in all three languages. An actual local rollback command was refused before stopping the service. The service PID, both binary checksums and permissions were unchanged. This guest used a simulated previous-version directory and was removed after the test.

### Validation messages and public port conflicts

A public port conflict now has a message ID and a decimal string for the port. [Audit tests](../src/trace.rs) reject extra arguments, unknown combinations and out-of-range values before writing a reason. [Journal](../tests/event_languages.cjs) and [publication](../tests/proxy.cjs) checks in Chromium and WebKit kept `18080` unchanged while switching the explanation. The original evidence is still available. No underlying I/O error is included in presentation metadata.

The locked suite passed 825 Rust tests with eight opt-in tests skipped in the first run, plus 67 JavaScript tests, 37 HTTP and 17 agent scenarios. Separate runs passed the three Caddy and Traefik scenarios, renewal with Pebble, catalog signing and validation of rendered Compose files. These checks used local fixtures.

### Public causes and recovery results

An explicit `message` parameter can carry a public server detail up to four levels deep. [Rust](../tests/cases/language.rs) and [JavaScript](../tests/language.test.mjs) checked the same restoration message in English, Russian and German. Both rejected unknown keys, non-server text, extra fields, invalid arguments and excessive nesting. Unstructured public details were labeled as original text. The broker tests checked that an underlying diagnostic and nested control hints were absent from the outer code and the stored audit reason.

The focused run passed 157 Rust tests, 68 JavaScript tests, six catalog tests and 17 agent scenarios. Three opt-in local proxy checks also passed. Chromium and WebKit kept source evidence unchanged through an in-place language change. At the preceding validation checkpoint the test-only instrumented installation copy measured 66,100,008 bytes against the unchanged 67,108,864-byte limit.

### Profiles and a late schedule response

[Profile comparison](../src/profiles.rs) now checks minute counts, thresholds, retention periods, proxy names and explicit backup facts. The signed-in reader can change the language without changing the review or its requested fields. A fresh comparison is required if the actual settings change. Pre-upgrade comparisons use the former fingerprint format and must be regenerated. Existing profile settings, exceptions and recorded receipts remain unchanged.

[Four profile scenarios](../tests/automation_scenarios.py) included one plan reviewed in three languages and applied in a different language from the initial comparison. Another writer changed the retention configuration between two steps. The first step remained verified, the second stopped, and the competing change survived. [The live browser](../tests/automation_browser.cjs) switched languages inside a mobile confirmation without losing the selection. The focused run passed 56 Rust tests, including eight counts in three languages and a Unicode truncation check, and 68 JavaScript tests.

The [schedule regression](../tests/automation_regression.cjs) delivered the final backup inspection response after the dialog closed and before its old controls were removed. Both Chromium and WebKit initially reopened the editor. After the fix the dialog stayed closed, a deliberate second edit worked and no extra action ran. A separate Linux Chromium run collected V8 counters.

### Size and startup checkpoint

Two Linux x86_64 builds from `ffb0383` show what is delivered and what is measured. The local release was 13,139,622 bytes with `gzip -9n` and 27,980,464 bytes as an installed musl executable. The published `v0.18.1-rc.2` comparison was 11,902,950 and 26,014,128 bytes respectively. All embedded site assets in that local snapshot totaled 1,873,034 bytes, including 611,350 bytes of language data. The release settings are unchanged.

Each build started 12 times after one warm-up, alternating the order of local builds and the previous candidate. Each test used a new home and loopback port with setup completed before timing. A 1 ms polling interval gave median time to the first successful `/healthz` of 5.66 ms for the local release and 5.74 ms for the previous candidate. This small difference does not establish a speed change. At 150 ms after loading `/` and `/app.js`, median resident memory was 14,636 and 13,386 KiB respectively, including mapped file pages. Anonymous proportional memory was 1,604 and 1,462 KiB. Measurements describe an idle process in WSL with the filesystem cache warm. They do not measure an active VPS workload.

The [coverage build](../tests/coverage.sh) is larger because the application uses the development profile. At `55f80ac`, optimizing 12 additional uninstrumented third-party libraries for size reduced the [test installation copy](../tests/coverage_copy.sh) from 66,165,080 to 63,398,216 bytes. Both copies retained all three runtime profiling sections byte for byte relative to their original executables. The 67,108,864-byte installation limit is unchanged. The two instrumented builds measured the same 73,379 production lines and 2,787 named functions. Their line and function locations and counter multiplicities matched after removing temporary build-directory names. The same six language tests exercised identical source lines. Optimizing the application itself changed the measurement and was rejected.

The comparison used a local Rust 1.100.1 toolchain, locked dependencies and two source copies that differed only in [the list of size-optimized dependencies](../tests/coverage.sh). Verification passed 44 CI checks, four coverage summary tests, actionlint, ShellCheck, 827 Rust tests and 175 control, agent, maintenance, insights and HTTP scenarios. Eight opt-in Rust tests ran separately with local Caddy, Traefik, Pebble, Compose config, a disposable catalog key, HTTPS S3, SFTP and an isolated Fail2ban fixture. No containers were started by the Compose config check.

One offline Ubuntu 24.04 guest installed the smaller file byte for byte and ran the service as `arivo`. The test enrolled a temporary owner and read the overview and profile list in three languages. The installer, CLI and service produced nonempty LLVM profiles. A second guest ran the isolated Fail2ban check with the same instrumented test binary and recorded counters. Both guests had no network adapter and were removed after the checks. The local Rust and HTTP runs with seven opt-in cases measured 2,485 of 2,787 named functions. This excludes the separate guest profile and the remaining browser and installation suites. The full CI gate is still required.

Five direct scenarios now cover an unrecognized client with a hidden header, stable warning order in a remote package scan, invalid periods rejected before invoking Docker, volume identity after replacement and application evidence omitted for a restricted backup reader. The repeated functional run passed 54 Rust tests, 37 HTTP scenarios and a separate local Caddy check. [The journal test](../src/request_agent.rs) checks that the original client data is absent and visibility restrictions remove the label as well. [The backup test](../tests/cases/backup_listing.rs) compares an authorized scoped reader and an application with a local active record. A focused LLVM run confirmed entry hits for all five.

### Maintenance, interrupted writes and reports

[Maintenance](../src/care.rs) includes validated requests, step kinds, target identifiers, expected state, version pins and recipient identities in the review. Display language, labels and explanations are outside that calculation. Legacy saved text without a key is labeled as original on read. [The API tests](../tests/automation_scenarios.py) verified one plan in English, German and Russian, unchanged stored data, a losing concurrent edit, interruption before consent, uncertain outcomes and a lost agent acknowledgement. A stale cycle stayed invalid. Reconciliation queried the original dispatch and the agent executed one write. [The browser test](../tests/care_recovery_browser.cjs) switched languages in the open confirmation and sent one resume with the original ID, cycle and impact flag.

[Local delivery tests](../tests/cases/notify.rs) inspected German and Russian queue entries for the same report. Editing one destination's language left the period and queued bodies unchanged. The next report used the new language only on that destination. A separate disposable TLS receiver accepted the reviewed webhook once. An unreviewed replacement route was refused. This used synthetic destinations. No real external message was sent.

The repeated runs passed 74 focused Rust tests, 68 JavaScript tests, six catalog tests and 67 maintenance scenarios. An additional seven targeted scenarios included legacy evidence and the new three-language checks. The local browser suite passed against a running panel.

### Operation receipts and lost replies

Approval, decline, failure and unknown-result entries in the [controller](../src/control_queue.rs) now use operation IDs and structured events. The [fault-injection checks](../tests/control_scenarios.py) reject a write by its event key independently of message language. A failed operation does not authorize another attempt. The test read the same operation from three languages and verified a single dispatch after a lost reply. The original command and credentials are excluded from the receipt.

Review found a conditional branch in the draft that could bypass field removal on a synthetic failed backup receipt. [The regression](../tests/automation_scenarios.py) first returned an error, a snapshot ID and an index flag after read permission was withdrawn. The corrected version returns only the original, labeled error in all three languages. A new failure includes the stable reason separately. An additional old assertion was updated to check the event key and the localized instruction to verify the result. The final rerun passed 43 control and 68 maintenance tests. Focused checks also passed 39 Rust tests and 68 JavaScript tests. Chromium and WebKit exercised approvals, stale login responses and one-time values.

### Approval field names and values

The controller keeps the existing summary and approval proof. The separate [field descriptions](../src/review_text.rs) use only reviewed public keys, including data for nested settings. Unknown names, user input, array values, file digests and ports remain literal. A field without a public source entry cannot be displayed. An apparent template embedded in a name stays plain text. The [access-log test](../tests/control_scenarios.py) compared unrestricted, restricted and 128-item lists across three languages. The [approval dialog](../tests/operations_review_controls.cjs) retained the open list, its last domain and the same decision ID while switching languages in Chromium and WebKit. Eight focused Rust tests, 68 JavaScript tests, 43 control and eight selected automation cases passed.

### Full plans, cleanup and transfer safety

[Review data](../src/review_text.rs) keeps all source lines if a translation is missing or an item count differs. A first draft imposed a limit of 256 projected entries. A valid maintenance window can include 304, so the final check uses the complete source length. Tests covered a missing key, a shorter original and all 304 entries. [The mobile cleanup dialog](../tests/cleanup_controls.cjs) switched languages while retaining exact paths, days, the reviewed decision and the warning about scheduled deletion. The API tests covered time slots, profile fields, service conditions and parallel launches.

[Migration checks](../tests/cases/migration.rs) read outcomes from three languages with separate databases and authenticated connections. A lost activation reply did not restart the source or repeat the transfer. Failed, completed and unknown cases kept the same target IDs and source states. The run included the encrypted snapshot fixture with local restic and two mTLS agents. The scripted brokers replace host mutations. Chromium and WebKit covered cleanup, approvals, backup recovery and placement status.

Initial checks passed 72 Rust tests, 68 JavaScript tests, 43 control and 68 maintenance scenarios. After the list-limit fix the repeated run passed 51 Rust tests plus five control and eight automation scenarios.

### Service inventory and automatic restarts

[Local inventory](../src/services.rs) and [deployment checks](../src/deploy.rs) use completeness and availability for each source. A partial Docker result does not invalidate a complete systemd result or authorize a restart based on an absent container. A compatibility branch accepts only the known responses for older inventories without status flags. The repeated service test changed the warning while retaining the same source flags and checked that a missing or incomplete source never confirmed an automatic restart. [A monitoring-only agent](../tests/agent_scenarios.py) returned the same inventory version in all three languages. Reading the translated warning did not request another Docker scan. The test broker accepted no management command.

After formatting and lint fixes, 166 Rust tests, 68 JavaScript tests, 68 maintenance and 17 agent scenarios passed. A separate observer run and three focused permission and inventory checks passed. [Chromium and WebKit](../tests/docker_browser.cjs) switched languages without rereading the service list and kept the Docker tab independent of an unavailable systemd source.

### Rule actions and recovery

[Automatic rules](../src/triggers.rs) retain the last action separately from the current observation. The short delay, suppression after firing, missed samples and the minimum interval now have stable IDs. An initial assertion checked only the last status after a gap. The replacement verifies both the gap and the subsequent waiting message in all three languages. Reading an uncertain result in a new language preserved the generation, timestamp and one restart attempt. On revocation the rule remained paused.

The repeated runs passed 98 Rust tests, 68 JavaScript tests, 68 maintenance and 17 agent scenarios. The live browser retained the user-entered name and threshold while changing a rule preview. Chromium and WebKit checked the open schedule and approval flow.

### Delivery interfaces

The [destination check](../tests/cases/notify.rs) exercised scheduling, multiline reports, incidents, updates and SSH using four synthetic recipients. It checked the 20 resulting rows including their languages, literal braces in the payload, repeat periods, original delivery order and preservation across a subsequent preference change. Sixty-seven focused notification, rule and release checks passed. The second local run passed 86 checks for maintenance, monitoring, jobs and SSH with one environment-specific Fail2ban fixture run separately.

### Per-invocation CLI language

[The CLI](../src/cli.rs) keeps the option names, value names, version and exit codes. A flag overrides the environment for one invocation. Unsupported values fall back to English. The CLI test matrix exercised 12 public commands, 108 long, short and help-subcommand invocations, and nine argument errors. The review removed a fallback that could downcast through an outer error to a nested message with private arguments. The regression checks redaction while preserving the operating system error number for a bind failure. A separate [HTTP case](../tests/http_scenarios.py) exercised flag precedence, localized loopback LAN instructions and refusal for an unapproved host. The merged run passed 67 Rust tests, 38 HTTP and 17 agent scenarios.

### Signed standalone installation

[The generator](../tools/installer_catalog.py) supplies reviewed strings to POSIX scripts. [Offline tests](../tests/installer_languages.py) verified reproducible output, help and invalid inputs, quoting, ordered arguments, the one-time setup label and generated shell syntax. The local runs included 58 Rust tests, mock firewall checks, 44 CI tests, package checksums and a temporary signing key.

Two isolated Ubuntu 24.04 guests received a local signed package. Both rejected a damaged archive before installation, installed in German without prompting, started the service as the unprivileged user, registered a disposable owner and verified the five basic permissions. The settings and overview worked in three languages. Reinstallation in Russian preserved the owner and the hash of the permissions file. It issued no new setup code. In the first guest a child process could not write an LLVM profile to the root-owned test folder. Repeating the test with a dedicated profile directory removed the warning. Both guests were removed. The instrumented installation copy for this check was 63,761,048 bytes.

### Recovery, removal and rollout

[Repair and removal checks](../tests/cases/removal_recovery.rs) keep the same resource ID, expected state and data choices while changing the explanation. The panel separately records successful removal and incomplete cleanup. [Update checks](../tests/cases/update.rs) retain the original state file, version and request ID on a language change. [Fleet scenarios](../tests/cases/fleet.rs) distinguish a missing installer, a different release track, missing setup and a private agent without comparing translated sentences.

The integration passed 153 Rust tests, 38 HTTP and 17 agent scenarios. The [removal](../tests/instance_removal.cjs) and [release](../tests/release_languages.cjs) fixtures passed in Chromium and WebKit. An interrupted or uncertain response did not trigger a repeat deletion.

### Package manager messages

The [package adapter](../packaging/packages.py) emits reviewed IDs and named arguments for APT and DNF. Package names, selected versions, transaction checks and receipts stay independent of the displayed language. An unavailable source and an incomplete download retain their distinct stages. A language change neither authorizes a held package nor submits the review again. The [browser checks](../tests/package_languages.cjs) covered a blocked package, approval, a failed outcome and the separate SSH protection notice in Chromium and WebKit.

Seventeen Python tests and a local APT test with a signed synthetic repository passed. The local run passed 18 focused Rust tests, 68 maintenance and three control scenarios. It did not install system packages on a workstation or a VPS.

### Telegram, Discord, mail and webhook delivery

[Delivery rendering](../src/notify.rs) selects each recipient's language before recording the plain body and its provider metadata. Automatic retries preserve this choice, even after restart. A superseded deferred transition has a separate identity. Long Telegram and Discord bodies use a complete UTF-8 attachment when the escaped text exceeds the provider limit. The durable message limit is 64 KiB with an explicit refusal above it. The tests use loopback HTTP, TLS and SMTP fixtures. They include rate limiting, a preference change between attempts, markup and emoji, stable mail Message-IDs, frozen Telegram controls and byte-for-byte image comparisons. No external recipients were contacted.

The [charts](../src/chart.rs) use neutral marks, numbered metrics and full captions in the destination language. The six rendered fixture images were inspected separately, including gaps in observations and direction arrows. In an unoptimized local microbenchmark with warm caches, nine batches of 500 synthetic summaries measured a median of 3.726 µs for one old summary and copies versus 252.261 µs to construct and render for four recipients, including 218.324 µs for rendering an existing event. This excludes storage, graphics, network and release optimizations.

The integrated run passed 138 Rust tests, 11 insights scenarios, 68 maintenance scenarios and six catalog tests. In a separate Polish fixture the Telegram-only language survived HTTP 429 and a restart without changing the existing panel or mail preferences.

### Firewall approval compatibility

[The v1 projection](../src/network_approval.rs) preserves the existing field order and wording used to identify a reviewed change. Localized text is added only after computing the key. Tests checked four earlier keys for dual-stack insertion, an overlap, an edit and a deletion in all three languages. [Rollback readers](../src/netchange.rs) retain the original record format and do not require new optional labels. A change of language or an absent label cannot confirm a pending network operation.

The integration passed 52 Rust tests, 38 HTTP and three selected control scenarios. An unrelated storage provider check uses a separate fixture. Chromium and WebKit exercised the Docker warning, cancellation, UFW status and the read-only agent view.

### Scheduled work and backup results

The [scheduler](../src/jobs.rs) writes a structured description and a stable fallback, including saved snapshot IDs and the distinction between an unknown outcome and a skipped backup. It records terminal state before audit and delivery. A language change or a failed delivery cannot dispatch a second backup. Historical rows with no stable ID remain original text. The regression passed 106 Rust tests, 43 control scenarios and 68 maintenance scenarios.

### Proxy and HTTPS checks

[Proxy approval](../src/gateway.rs) still uses the v1 proof. DNS and proxy blockers are rendered separately, including the selected port and hostname. The check for a pending HTTPS response accepts the defined public error with a matching canonical address. An unrelated error containing similar words is not a successful check.

The run passed 60 Rust tests, three additional Caddy and Traefik tests on loopback, 38 HTTP and 17 agent scenarios. The local Pebble certificate authority exercised HTTP, renewal via ALPN and a conflict without public issuance. Browser fixtures in Chromium and WebKit included domain handoff, connection loss, cancellation and pending rollback.

## D. Guides and cross-version checks

### Documentation review

The English pages and their Russian counterparts covered 48 topics at the first documentation checkpoint. The [documentation validator](../tools/i18n_docs.py) compares links, example commands, heading structure and the source and translation revisions, and checks switches on the same topic. The independent Markdown rendering pass covered 96 pages, 2,764 link and image occurrences, 20 images and 460 older fragments. Existing Russian screenshots have captions in both editions. External addresses were checked for syntax and target parity without sending HTTP requests.

The integrated branch passed ten documentation tests, six catalog tests, five Node language tests and 44 tests for the CI helpers. Repeated generation produced identical files. The runtime catalog and release-note inputs were identical in a standalone copy without guides. The partial Polish index fixture changed four files and left the runtime package unchanged.

### Critical copy and independent AI review

The requested language checks were **AI reviews in English, Russian and German**. Three independent reviewers checked warnings in context, followed by two rounds of corrections and verification. The final review of the new strings and release notes used the same three languages. No human linguistic certification is claimed. The reviewers checked the action, its scope, the affected data or account, the remaining risk and what to do if the operation cannot complete.

| Decision | English | Русский | Deutsch |
|---|---|---|---|
| An action can run immediately | Allow immediately | Разрешить сразу | Sofort erlaubt |
| Confirm a reviewed launch | Confirm launch | Подтвердить запуск | Start bestätigen |
| The latest version is a test build | Prerelease for testing. | Предрелиз для проверки. | Vorabversion zum Testen. |

The initial review led to changes in the descriptions of SSH access loss, sign-in notifications, external recipients, app downtime, firewall exposure, cleanup filters, migration and rollback. Unsupported assumptions about network access were checked against the actual listener. The original signed catalog and previous approval identities were preserved.

### Final language coverage

Each of the three product languages has 11,715 message IDs. This includes 6,054 for the panel, 5,320 for the server, 233 for the CLI and installer, 26 shared messages, 56 Telegram entries, 23 delivery messages and one each for Discord, mail and webhooks. Counts refer to entries, including templates and plural forms under a single ID. They do not measure screen count, language quality or test coverage.

The three release histories each cover 34 versions and 198 changes. The [release history check](../tests/release_languages.cjs) verifies language and version fallback. [Live browser tests](../tests/browser.cjs) check the order of the installed history, version uniqueness, the current entry, the previous release and the oldest entry after switching languages. The release-specific [upgrade guide](review-0.19-rc1.md) brings the total to 49 paired pages. German users see a labeled English guide for the same version.

The [catalog guard](../tools/i18n_guard.py) checks message references and newly introduced product text. Its [negative fixtures](../tests/language_guard.py) include English text, missing keys and changes to an explicitly reviewed exception. [The fourth language](../tests/fourth_language.py) is an isolated synthetic fixture. It checks an independent guide, Telegram, a draft panel, activation, repeat generation, rollback, restored preferences and a pending delivery across a restart. Polish is absent from the shipped selector.

### Equivalent actions and refusals

The following checks ran in English, Russian and German. The same names, source IDs, commit hashes, time instants and confirmation data remained in use. A changed input still required a new review.

| Surface | Scenario and boundary |
|---|---|
| Account and access | [First login](../tests/http_scenarios.py) used a fresh loopback panel per language. A temporary setup choice did not change the new account's saved default. The [member test](../tests/identity_scenarios.py) checked a translated HTTP 403 with the same cause and saved profile. |
| Launch, templates and updates | [Private Git](../tests/private_git_languages.cjs) used a controlled repository, branch and build proof. In the live panel, 24 templates retained their hashes and non-display values. The [dependency review](../tests/dependency_update_browser.cjs) rejected a stale revision. [Package review](../tests/package_languages.cjs) preserved the failed transaction and its original evidence. |
| Backup and recovery | The [backup dialog](../tests/backup_placement_controls.cjs) preserved the selected destination, snapshot and keep option. It did not send a request on a language change. A separate disposable host restored an isolated copy with SQLite while the original application remained available. |
| SSH and notifications | The [browser fixture](../tests/ssh_protection_browser.cjs) checks the selected server, separate consent for external delivery, stale reads and a delayed fleet refresh while the alert editor is open. An older agent without listener evidence keeps inspection and supported unblocking. It cannot apply a new restriction. |
| Logs and projects | [Source selection](../tests/source_logs.cjs) and [role tests](../tests/basic_access.cjs) cover one and several sources, partial inventories, project and group grants, virtual journals, failed reads and separate export rights. A systemd download omits the Docker field. A Docker download retains its selected ID. |
| Cleanup and confirmation | [Cleanup](../tests/cleanup_controls.cjs) preserves the scheduled minute and the set of affected files. A separate offline guest rejected both stale cleanup confirmations, retained an open log and a backup, and ran report and automatic modes on the scheduled minutes. [Approval tests](../tests/operations_review_controls.cjs) distinguish a pending decision from a confirmed write. |

### Layout and accessible controls

A controlled browser pass measured first run, sign-in, profile and ending sessions. It used the three product languages and an [expanded test locale](../tests/pseudo_language.cjs), at 320×680, 390×844, 680×320, 844×390, 768×1024 and 1440×900 CSS pixels. Chrome passed 192 layout checks at 100% and 200% page zoom. WebKit passed 96 at 100%. The larger root font was tested in both engines. In Chrome, a 640×1360 viewport at 100% became 320×680 at 200%, with device pixel ratio changing from 1 to 2.

All 72 keyboard paths reached language selection, cancel and confirm with visible focus. The tests inspected accessible names, tooltip associations and the position of status messages. The narrower German profile initially clipped a language control. It now wraps inside the dialog. No full screen-reader session was performed. WebKit page zoom was not inferred from a font-size change.

The [CI workflow](../.github/workflows/ci.yml) uploads the `arivo-ui` artifact. Look for `ssh-port-mismatch-ru-320.png`, `private-git-confirm-en.png` and `dependency-review-de-320.png`. Local comparison captures also include WebKit and the expanded text fixture. They use synthetic accounts and targets.

### Continuity, installation and rollback

A local test started from the signed Linux x86_64 build of 0.18.1-rc.2, changed to a 0.19.0-rc.1 candidate, restarted it, returned to the old executable and restarted the candidate. The owner, operator and viewer retained their assignments. Thirteen subscriptions, nine scheduled instants and 34 delivery records survived. Two pending proposals expired across restart without execution. A loopback mTLS panel and agent pair also ran with each side upgraded first. A disconnected agent reported unavailable and recovered its original identity. External messaging providers were not contacted.

A separate Ubuntu 24.04 guest installed the earlier executable and applied a locally signed candidate from an offline mirror. With only `connections`, manual rollback retained the database and permissions. Each of the five new permission names blocked an incompatible rollback before the service stopped. A saved SSH overlay with a new key-sign-in field blocked rollback, while a custom port alone did not. The old settings dialog could not overwrite permissions after the switch. [A legacy installation](../tests/lab_published_upgrade.py) also rejected an attempt by another build to create its first policy.

The [container test](../tests/lab_panel_container.py) covered German installation, refusal to replace an unrelated container, native and Docker operation, two local HTTPS names and preservation of running applications across mode changes. The [basic profile](../tests/lab_basic_permissions.py) allowed installation, application logs and monitoring of an external container. Monitoring changed no process ID or management right. A separate [OpenSSH trial](../tests/lab_ssh_config.py) rejected early confirmation, required new SSH sessions, checked PAM and a second factor, and restored the configuration after the panel stopped. Software emulation had produced inconsistent read deadlines. The complete rerun used hardware virtualization with the original 180-second timeout.

### Size, startup and release checks

A local release-profile candidate with catalog `65f15f0db26d5b02f436a583` measured 13,606,985 bytes as a gzip archive and 28,820,272 bytes unpacked. The official 0.18.1-rc.2 reference measured 11,902,950 and 26,014,128 bytes. These measurements cover the entire x86_64 executable. The separate instrumented CI copy measured 65,248,520 bytes at an earlier checkpoint, below the unchanged 67,108,864-byte limit.

After one warm-up per build, 16 alternating runs per version used fresh homes, a loopback listener and 1 ms polling for `/healthz`. Median time to the first successful response was 5.907 ms on the reference and 5.613 ms on the candidate. The ranges overlapped. Median resident memory 150 ms after loading `/` and `/app.js` rose from 13,590 to 14,388 KiB. Anonymous proportional memory rose from 1,538 to 1,744 KiB. This small, warm local test cannot predict a cold boot on an arbitrary server.

The English repository descriptions were verified for 19 labels and 18 milestones. Names, colors, states, identifiers and issue associations were retained. Existing discussion and earlier commits were preserved. The [catalog check](../tests/check_catalog.sh) tests the first merge into a branch without release tags against a reachable earlier tag. An entirely untagged history still fails.

These are staged checks. The exact combined revision, CI coverage and artifacts belong to the pull request and tag runs. Publication checks must compare both architectures, signatures and the stable channel. The public issue chooser can be checked only after the templates reach the default branch.
