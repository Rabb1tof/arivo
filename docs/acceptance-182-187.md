<a id="приёмка-arivo-по-задачам-182187"></a>

# Arivo acceptance for issues #182–187

<!-- arivo-languages -->
**English** · [Русский](acceptance-182-187.ru.md)
<!-- /arivo-languages -->

This series takes an operator from inspecting a running container to reversibly linking an external Compose project without unsolicited server changes. The baseline is [v0.18.1-rc.2](https://github.com/Rabb1tof/arivo/tree/v0.18.1-rc.2). Work is on `feat/operations-182-187`. The plan is a combined PR to `integration/roadmap` followed by prerelease verification and a history-preserving PR from `integration/roadmap` to `main`. This series excludes the stable channel, production servers and [#116](https://github.com/Rabb1tof/arivo/issues/116).

<a id="как-принимаем-работу"></a>

## Acceptance process

The tables cover 193 mandatory items across six issues. There are 32 scenarios with five items each and another 33 end-to-end checks. The final number after the last period is the item’s position in the original list. E denotes stage-level end-to-end acceptance. The linked issues describe fixtures and additional conditions.

- Each stage receives a separate commit, review against criteria and fresh review after fixes. Check permissions, stale responses, agent compatibility, errors, operation cost, instructions and automated tests.
- “Passed” means the stated method provided evidence. “Partial” identifies outstanding checks. An empty result never counts as success. Browser scenarios use mouse, keyboard and emulated touch with rotation. Use disposable environments for actual reboots and installations.
- Before release, conduct three additional reviews of the full change. Check acceptance and permissions, then failures and compatibility, then the final commit and package contents. Every finding needs a fix, test and repeat check.
- After resolving findings, check CI for the source branch, PR and integration commit. Tag only a verified tree. Prerelease requirements include successful tag CI, signatures, checksums, sizes and installation on x86_64 and aarch64, upgrade and preservation of the previous stable release.

<a id="дополнительные-условия-этого-предрелиза"></a>

### Additional prerequisites for this prerelease

Before opening a combined PR, test and separately review the SSH changes, [#189](https://github.com/Rabb1tof/arivo/issues/189) and [#188](https://github.com/Rabb1tof/arivo/issues/188). After #189, check all 43 items of #188 in four sequential stages, including language independence, compatibility and review of critical warnings. For SSH, check notification visibility and per-node settings, matching Fail2ban and sshd ports, safe editing with a new sign-in check and recovery of previous conditions. All nine items of #189 are mandatory. The owner of a new panel must be able to install an app and monitor services with clear permission boundaries. Reinstallation preserves choices and grants no extra rights to members or agents. These checks are separate from the original 193 items. All changes undergo three combined reviews before release.

| Stage | Issue | Items | Passed | Partial | Remaining |
|---|---|---:|---:|---:|---:|
| 1 | [#182 · Docker status, container search and one-click logs](https://github.com/Rabb1tof/arivo/issues/182) | 35 | 35 | 0 | 0 |
| 2 | [#183 · External Compose inventory, replicas, ports, data and permissions](https://github.com/Rabb1tof/arivo/issues/183) | 35 | 35 | 0 | 0 |
| 3 | [#184 · Selected service logs, error investigation, alerts and cleanup](https://github.com/Rabb1tof/arivo/issues/184) | 35 | 35 | 0 | 0 |
| 4 | [#185 · Explain server load, discovered services and startup after reboot](https://github.com/Rabb1tof/arivo/issues/185) | 30 | 30 | 0 | 0 |
| 5 | [#186 · Simplify access, private Git, deployment review, recovery and domain setup](https://github.com/Rabb1tof/arivo/issues/186) | 41 | 41 | 0 | 0 |
| 6 | [#187 · Find Compose and .env files and manage a running project without recreating it](https://github.com/Rabb1tof/arivo/issues/187) | 17 | 17 | 0 | 0 |

<a id="этап-1--182"></a>

## Stage 1 · [#182](https://github.com/Rabb1tof/arivo/issues/182)

Checks used `b812241` with the changes for this stage. [Chromium](../tests/docker_browser.cjs) and [Node](../tests/docker-state.test.mjs) used test data. [HTTP](../tests/automation_scenarios.py) used a temporary panel and a substitute executor. Two disposable offline VMs ran an installed panel, Docker 29.1.3 and Compose 2.40.3. [observe_container](../tests/lab_external.py) confirmed status, port, log selection and preserved PID on a stale command. The second run also checked created without HEALTHCHECK beside running with a failed check. Both exited 0.

Review identified missing Health, possible confusion between same-name containers, a late list response and mixing error text with logs. After fixes, these cases, an mTLS test and separate export denial were rechecked. All 731 regular Rust tests, 30 Node tests, Clippy and 37 CI checks passed. Eight specialized Rust tests run separately. Coverage copy size fell from 67,209,032 to 64,450,112 bytes with the 64 MiB limit intact and all counter sections verified.

<a id="011--фактическое-состояние-контейнера"></a>

### [01.1 · Actual container state](https://github.com/Rabb1tof/arivo/issues/182#s-01-1)

Seven-phase tables in Node and Rust, phase changes in Chromium and Docker in a VM.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 01.1.1 | Even the owner sees no Start action for restarting, paused or removing. | Passed | Chromium showed no Start button in any of the three states. Node and Rust checked the transition table. |
| 01.1.2 | A confirmed exited container can start with management rights. Observers lack the action. | Passed | Exited allowed confirmation. The observer node showed no button. |
| 01.1.3 | The restarting → running transition updates the row in place without a false Stopped event. | Passed | The list accounts for restarting. In `services.rs`, transition tracking is limited to running and exited for the same ID. |
| 01.1.4 | Unknown status from an older agent prevents acting on a guess. | Passed | A legacy Chromium response lacking ID and phase allowed only diagnostics. |
| 01.1.5 | Send `restarting → running → removing` in sequence for one ID, delaying the middle response. Preserve the final phase without an incorrect Start action. | Passed | In Chromium delayed running arrived after removing. The Removing label stayed. |

<a id="012--процесс-запущен-приложение-готово"></a>

### [01.2 · The process is running. Is the app ready?](https://github.com/Rabb1tof/arivo/issues/182#s-01-2)

Docker readiness checks and an independent external check in Chromium.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 01.2.1 | Running and unhealthy still counts as running with one warning. | Passed | Docker in the VM confirmed both states. The row had one failure label. |
| 01.2.2 | Starting shows waiting without a false incident. Unsupported data appears unavailable. | Passed | Node distinguished starting, none, missing data and healthy without a false alarm. |
| 01.2.3 | Only the recovered check updates. An external error stays visible. | Passed | In Chromium an unhealthy to healthy transition retained the external error. |
| 01.2.4 | Unhealthy alone never implies HTTP 503. | Passed | The card takes HTTP status from a separate domain check response. |
| 01.2.5 | Restore internal health while leaving the external request broken for one app. The internal status recovers and external warning remains. | Passed | Chromium showed internal recovery and continued external HTTP 502. |

<a id="013--насколько-свежи-данные"></a>

### [01.3 · Data freshness](https://github.com/Rabb1tof/arivo/issues/182#s-01-3)

Different inventory responses, delays and permission revocation in Chromium.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 01.3.1 | An empty success, timeout and partial result produce three distinct views. | Passed | Chromium distinguished empty success, 503 and partial results. |
| 01.3.2 | Refreshing the chart leaves the old list timestamp intact. | Passed | The table time belongs to its source. The metric handler updates only row values. |
| 01.3.3 | A slow response during server switching must never show another server’s data. | Passed | Chromium delayed local and selected watch. Only the watch row remained. |
| 01.3.4 | A successful read with a new ID switches the card into reconciliation mode. | Passed | A new full ID triggered a replacement warning without controls for the previous object. |
| 01.3.5 | Simulate empty success, partial results and timeout on one server. Only the first shows “No containers”. Revoking access hides any cached copy. | Passed | Chromium checked three consecutive responses. No previous rows survived 403. |

<a id="021--найти-контейнер-по-порту-образу-или-id"></a>

### [02.1 · Find a container by port, image or ID](https://github.com/Rabb1tof/arivo/issues/182#s-02-1)

Exact ports and IDs in Node, sorting, request counts and screen width in Chromium.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 02.1.1 | 8080 and 8080/tcp find the API and exclude 18080. | Passed | Both Node and Chromium excluded 18080 and 8080/udp for 8080/tcp. |
| 02.1.2 | A short ID and demo/shop:1.4 find the same row and show the matched field. | Passed | Node checked the tag and shared ID prefix. Chromium found the replica and displayed the field. |
| 02.1.3 | A zero CPU reading sorts separately from unknown. | Passed | The standard `service_sort.cjs` scenario verified numeric order, unknown and zero. |
| 02.1.4 | At 320 pixels the name, status and log button remain visible. | Passed | The 320×740 Chromium capture showed all three, including a dedicated log button. |
| 02.1.5 | Check replicas sharing an internal port, two short IDs with the same prefix, IPv6 and sorting unknown readings. Typing avoids a request per character. | Passed | Node covered IPv6 and two replicas. Chromium read counts stayed constant while typing. |

<a id="022--понятная-карточка-с-первого-экрана"></a>

### [02.2 · A useful card at first glance](https://github.com/Rabb1tof/arivo/issues/182#s-02-2)

Chromium navigation with a delayed response, replacement ID and keyboard return.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 02.2.1 | One click from the list opens the card. | Passed | Chromium opened it by selecting the name. |
| 02.2.2 | With history off, the summary stays useful and no empty chart fills the first screen. | Passed | With monitor=false the card showed image and ports and no chart element. |
| 02.2.3 | After switching A → B quickly, a late A response leaves B intact. | Passed | A late frontend response left the open db card unchanged in Chromium. |
| 02.2.4 | Focus returns to the name or to the list if the target is gone. | Passed | Checked focus on the original row and return to search after it disappeared. |
| 02.2.5 | Open an object from a long filtered list, use hardware Back, then repeat after removing it. Avoid automatically selecting a replacement with the same name. | Passed | Back navigation retained scroll in a list with 48 extra rows. Disappearance and ID changes were checked separately. |

<a id="024--логи-в-одно-нажатие"></a>

### [02.4 · One-click logs](https://github.com/Rabb1tof/arivo/issues/182#s-02-4)

Intercept executor requests, check mTLS streaming and return navigation in Chromium.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 02.4.1 | One click on Logs beside frontend opens only frontend even after viewing db and backend. | Passed | After the other two logs, each Chromium navigation read only frontend. |
| 02.4.2 | While paused, new messages preserve the selected line. | Passed | Chromium retained the selection after pause and a late chunk. |
| 02.4.3 | Closing and switching servers stops the old container stream. | Passed | Chromium navigation back invoked AbortController. Closing released the mTLS subscription. |
| 02.4.4 | Distinguish empty logs, denied access and unsupported drivers. | Passed | Chromium showed different messages for empty logs, denial and driver none. |
| 02.4.5 | View db and backend first, then open frontend Logs from the list. Intercept executor requests in the lab. From first request to close, no db or backend reads occur. | Passed | Live HTTP and a test executor recorded one request with the frontend ID after db and backend. |

<a id="e1--сквозная-приёмка-этапа-1"></a>

### [E1 · Stage 1 end-to-end acceptance](https://github.com/Rabb1tof/arivo/issues/182)

Compare the browser path, live API and Docker state in a disposable VM.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| E1.1 | On one fixture, go from port 8080 to frontend logs without settings or management permission. | Passed | A temporary panel observer found port 8080 and read only frontend. Write and export denials were checked separately. |
| E1.2 | Change state between opening the menu and confirming. Send no command to a replacement container. | Passed | A changed ID prevented dispatch in Chromium. A phase change to paused in the VM preserved the PID. |
| E1.3 | An older agent list retains available information without inventing success or failure for missing details. | Passed | A legacy Chromium response kept the name and unknown status warning. |
| E1.4 | Check desktop keyboard, phone touch and rotation. No required hover, lost selection or covered buttons. | Passed | Chromium at 1366×800, 320×740 and 740×320 with mouse, Enter, Esc, touch and Back. |
| E1.5 | Add automated checks for main outcomes and refusals, update guidance and prepare version-specific PR evidence distinguishing lab and simulated checks. | Passed | Guides and automated scenarios updated. Stage summary prepared for the combined PR. |

<a id="этап-2--183"></a>

## Stage 2 · [#183](https://github.com/Rabb1tof/arivo/issues/183)

[Node](../tests/docker-state.test.mjs) checks group calculations and exit reasons. [Chromium](../tests/compose_browser.cjs) uses controlled responses. [HTTP](../tests/automation_scenarios.py) checks a temporary panel, independent permissions and filtering on a test executor. [observe_compose](../tests/lab_external.py) runs in a disposable VM.

During review we added permission checks in summaries and metrics, rejected ID substitution, checked the previous access mode and restricted last exit history to the same engine and ID. Docker returned mount records in two orders over 25 consecutive reads of one container. Sorting by mount point made all comparisons match. A fresh VM rerun with Docker 29.1.3 and Compose 2.40.3 exited 0. Checks passed for four unchanged objects and the full cycle of granting, using and revoking a narrow permission. Review and tests were repeated after fixes. The full regular Rust run passed 735 tests and skipped 8 specialized cases. Clippy, 51 automation scenarios, 36 access checks, 14 agent cases and Chromium on a live local panel also passed.

<a id="023--почему-контейнер-завершился"></a>

### [02.3 · Why did the container exit?](https://github.com/Rabb1tof/arivo/issues/183#s-02-3)

Compare Docker data with the card for different exit reasons.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 02.3.1 | Explain 137 with confirmed OOM differently from 137 without confirmation. | Passed | Rust and Node separately check exit 137 with OOMKilled=true and without it. |
| 02.3.2 | A container never started must lack a false “Exited 0” record. | Passed | In Rust a created container with code zero had no exit result. |
| 02.3.3 | If logs are unavailable, the UI identifies the missing source. | Passed | Chromium named the source and distinguished missing permission, driver none and an empty log. |
| 02.3.4 | Two versions with the same name retain independent counters. | Passed | The restart count comes from the current inspect. A Rust test prevents exit records crossing IDs or engines. |
| 02.3.5 | Check `created` before first start, a clean batch job exit and two reasons for 137. Recreation under the same name must discard the previous code. | Passed | Rust checked created and both 137 cases. Node distinguished a one-off job with code 0. Chromium checked the exit interval request with full ID. |

<a id="031--проект-сервисы-и-реплики"></a>

### [03.1 · Project, services and replicas](https://github.com/Rabb1tof/arivo/issues/183#s-03-1)

Compare project membership and IDs against Docker before and after viewing and searching.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 03.1.1 | Group projects with the same name on different servers separately. | Passed | In Node identical labels across two engines and servers produced distinct keys. |
| 03.1.2 | A full snapshot retains a stopped member. | Passed | Chromium included an exited job. The VM included an exporter with exit 0. |
| 03.1.3 | A filter preserves the total number of accessible members without disclosing others. | Passed | Chromium retained the member count. HTTP excluded the hidden row. |
| 03.1.4 | Opening or grouping containers recreates none. | Passed | Docker snapshots matched before and after reads in the disposable VM. |
| 03.1.5 | Searching for `backend-2` shows that replica in its `shop` context. Group totals retain all accessible services. Filtering adds no unknown objects and leaves permissions intact. | Passed | Chromium found one backend-2 match with five services and six containers unchanged. A similar name without labels stayed separate. |

<a id="032--какая-часть-проекта-не-работает"></a>

### [03.2 · Identify the failing part of a project](https://github.com/Rabb1tof/arivo/issues/183#s-03-2)

Repeat service calculations on full, partial and restored lists.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 03.2.1 | The shop fixture shows 2 of 3, then 1 of 3 after API recovery. | Passed | Node confirmed the change from 2 of 3 to 1 of 3 after API recovery. |
| 03.2.2 | A second worker symptom cannot increase the number of failing services. | Passed | Two worker symptoms counted as one affected service. |
| 03.2.3 | Missing source information creates no fictitious missing replicas. | Passed | Node counted supplied replicas only. Conflicting sources marked membership incomplete. |
| 03.2.4 | Partial node availability must prevent an all-clear result. | Passed | A partial response produced a warning without confirming good health. |
| 03.2.5 | Check one service with several causes, a one-time job exiting 0 and a lost Docker response. Count confirmed failures only. | Passed | Node covered a one-time job, two symptoms and stale data. Chromium checked totals and individual replicas. |

<a id="051--где-действительно-доступен-порт"></a>

### [05.1 · Where is the port reachable?](https://github.com/Rabb1tof/arivo/issues/183#s-05-1)

Compare bindings and protocols with Docker and navigate to the selected port.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 05.1.1 | Show the local binding and external HTTPS together. | Passed | Chromium showed 127.0.0.1 with HTTPS for shop.test. Rust excluded inactive routes and replaced IDs. |
| 05.1.2 | EXPOSE without publishing creates no external address. | Passed | EXPOSE had no host field in Rust or the VM. Chromium showed no external link. |
| 05.1.3 | UDP navigation preserves protocol and server. | Passed | In Chromium, 8080/udp showed one exact binding. TCP and another ID were excluded. |
| 05.1.4 | Stale inventory never implies internet reachability. | Passed | The list makes no external availability claim. Navigation to an outdated port is hidden. |
| 05.1.5 | Compare local and wildcard bindings, an unpublished `EXPOSE` port, IPv4/IPv6 bindings and TCP/UDP with the same number. Opening details creates no rules. | Passed | Checked IPv4, IPv6, loopback, all interfaces and matching TCP and UDP port numbers. Chromium port checks preserved the rules. |

<a id="053--какие-данные-подключены-к-контейнеру"></a>

### [05.3 · What data is mounted in the container?](https://github.com/Rabb1tof/arivo/issues/183#s-05-3)

Compare Docker volumes and consumers, then repeat with restricted permissions.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 05.3.1 | A volume shared by two services counts once for disk use. | Passed | Three mounts shared one physical key in the VM. Chromium totaled 18 GiB, excluding an unrelated 42 GiB reading. |
| 05.3.2 | An owner with full access sees the stopped exporter. | Passed | Chromium showed db and a completed job on the volume. The VM counted the stopped exporter. |
| 05.3.3 | Restricted paths stay hidden in search and export. | Passed | HTTP results omitted the bind path and internal key. Search uses only authorized fields. |
| 05.3.4 | A snapshot of a different instance with the same name cannot mark this volume protected. | Passed | The card never treats matching names as verified restoration. Checked distinct identities of same-name volumes. |
| 05.3.5 | Use two consumers of one volume, one stopped. The owner sees both. A viewer with access to one learns no hidden name and receives no assurance that deletion is safe. | Passed | HTTP excluded the second target’s name and private path. The panel indicated limited scope with no deletion action. Rust checked hidden IDs in node metrics. |

<a id="041--что-именно-разрешено-оператору"></a>

### [04.1 · What is an operator allowed to do?](https://github.com/Rabb1tof/arivo/issues/183#s-04-1)

Check three roles in the UI, API and executor.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 04.1.1 | Observers cannot change images through either UI or API. | Passed | The observer node showed no write commands. HTTP rejected a write by a read-only member. |
| 04.1.2 | Restart-only mode excludes stop and route changes. | Passed | The API and VM rejected stop and image change. Route validation requires full permission for the ID. |
| 04.1.3 | A node-level denial cannot be overridden in the browser. | Passed | Local policy and HTTP tests verified executor authorization and denial of automatic startup. |
| 04.1.4 | After revocation an old form cannot perform the action. | Passed | HTTP rejected an old form after a mode change and a request after revocation. |
| 04.1.5 | Check an observer, restart-only operator and owner. Replacing an ID under the same name invalidates the old page. Changing mode enables no other automation. | Passed | Chromium checked modes and route and job warnings. HTTP rejected an unrelated ID. The VM covered restart followed by revocation. |

<a id="e2--сквозная-приёмка-этапа-2"></a>

### [E2 · Stage 2 end-to-end acceptance](https://github.com/Rabb1tof/arivo/issues/183)

Exercise both views, logs and return navigation. Compare Docker objects before and after.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| E2.1 | Check CPU sorting in flat mode, grouping, replica search, return from a card and node changes. | Passed | Chromium covered sorting, both list modes, backend-2 search, return to group and switching servers. |
| E2.2 | Open logs directly for a service and one replica. Navigating to frontend reads no db logs. | Passed | In Chromium, backend requested two replicas and frontend one ID. Exit history included time boundaries. |
| E2.3 | Compare IDs, state, permissions, networks and mounted volumes for a running project before and after viewing. | Passed | The VM compared IDs, full state, restarts, networks and every mount. The control record stayed intact. |
| E2.4 | Check desktop keyboard, phone touch and rotation. No required hover, lost selection or covered buttons. | Passed | Verified Enter, mouse, touch and rotation from 320×740 to 740×320 without horizontal overflow. |
| E2.5 | Add automated checks for main outcomes and refusals, update guidance and prepare version-specific PR evidence distinguishing lab and simulated checks. | Passed | Guides, Docker, HTTP and browser scenarios updated. Stage summary prepared for the combined PR. |

<a id="этап-3--184"></a>

## Stage 3 · [#184](https://github.com/Rabb1tof/arivo/issues/184)

The baseline was `4708f43`. Chromium checked [source selection](../tests/source_logs.cjs), [diagnostics](../tests/diagnostics_browser.cjs) and [cleanup](../tests/cleanup_controls.cjs) using controlled responses. A [temporary panel](../tests/automation_scenarios.py) tested concurrent reads, HTTP disconnect after acceptance, replay, independent sign-in and revocation. In a disposable VM with Docker 29.1.3 and Compose 2.40.3, tests read history of a stopped job and both replicas during live logging and checked events and slot release. The VM exited 0.

Review fixes covered selecting a second node from SQLite, unauthorized disclosure of a historical target, ID replacement when opening a receipt and one source failure blocking other exports. Reading a notification leaves the incident open. Reverification included 739 Rust tests, 35 Node tests, 62 maintenance checks, 9 diagnostic scenarios, HTTP, mTLS and live panel checks. No external delivery channels were used. The first combined live panel run timed out during member navigation. Two reruns succeeded, including one on a frozen copy without diagnostic changes.

<a id="052--от-ошибки-домена-к-нужной-строке"></a>

### [05.2 · From domain error to relevant log line](https://github.com/Rabb1tof/arivo/issues/184#s-05-2)

Follow the domain response to a confirmed source within the error interval.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 05.2.1 | Reach the relevant log from a verified 502 within two steps. | Passed | Chromium opened the log in two clicks. The request used the historical full ID and request time. |
| 05.2.2 | Without log permission, show only authorized route details and omit log contents. | Passed | An observer without log permission retained the HTTP response, with no open button or additional reads. |
| 05.2.3 | Changing domains after an incident preserves the historical target. | Passed | The route already pointed to today. Only the saved ID opened previous logs. |
| 05.2.4 | Separate different response sources. | Passed | Grouping distinguishes proxy, backend, ID and upstream code. Caddy and Traefik remained separate Chromium rows. |
| 05.2.5 | For a changed route, show previous and current targets separately. After losing log access, preserve permitted request details without content or hidden target names. | Passed | Saved and current targets were matched separately. Unconfirmed ID left selection empty. Restricted access omitted names. |

<a id="054--логи-одного-или-нескольких-сервисов"></a>

### [05.4 · Logs for one or more services](https://github.com/Rabb1tof/arivo/issues/184#s-05-4)

Exercise the issue’s source selection table and verify actual subscriptions and limits.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 05.4.1 | Selecting frontend → db → frontend → db shows frontend only, both, db only and an empty list. No other requests. | Passed | In both Compose views, four toggles generated two reads. Deselecting frontend left db alone and deselecting db cleared the feed. |
| 05.4.2 | Two replicas are available individually and together. Switching preserves period, search and pause. | Passed | Chromium retained one hour, INFO, search and pause after selecting the second replica. |
| 05.4.3 | With 5+ sources, show limits and gaps. One source failure leaves others working. | Passed | Six sources opened no unrequested streams. Of 20 sources, 19 worked, and the panel identified one driver failure and the four-stream limit. |
| 05.4.4 | Revocation removes a source from reads and exports. Leaving releases subscriptions. | Passed | A 403 removed the source from selection. Closing a stream in the VM released a pool slot. |
| 05.4.5 | Check each transition against visible lines, source array, executor calls and export. With `frontend → frontend + db → frontend` and delayed db, no db lines reappear. Empty selection never enables all sources or initiates export. | Passed | Both external and managed Compose passed the sequence. Verified requests, IDs, lines, delayed db and downloaded file contents. |

<a id="055--кто-и-когда-перезапустил-сервис"></a>

### [05.5 · Who restarted the service and when?](https://github.com/Rabb1tof/arivo/issues/184#s-05-5)

Compare user actions and external events on the timeline.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 05.5.1 | Preserve two independent restarts within one second. | Passed | Rust retained two restarts at different nanoseconds of the same second. Docker verified timestamp precision for two starts. |
| 05.5.2 | Redelivered events cannot duplicate a confirmed operation. | Passed | Reprocessing the same event batch after reopening the database retained the count. Repeating an HTTP UUID issued no second command. |
| 05.5.3 | An unknown initiator stays unknown without attribution to the owner. | Passed | External observations lacked a login in the database. Chromium indicated uncertainty. |
| 05.5.4 | A replacement ID keeps old history distinct from the new container. | Passed | Replacement retained both IDs. Log navigation used a specific ID and timestamp. |
| 05.5.5 | Reproduce a manual restart, a confirmed panel restart and redelivery of an event. Timing near an employee’s action cannot imply authorship. | Passed | Docker events remained distinct from the panel receipt. Verified external source, confirmed command, replay and unchanged PID during viewing. |

<a id="057--одно-уведомление-на-один-эпизод"></a>

### [05.7 · One notification per incident](https://github.com/Rabb1tof/arivo/issues/184#s-05-7)

Reproduce incident transitions, duplicate delivery and recovery.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 05.7.1 | Eight confirmed repetitions produce one card with eight markers. | Passed | Rust grouped eight signals into one record with eight markers. Chromium expanded them in place. |
| 05.7.2 | The same problem on a second node remains separate. | Passed | Importing for a second server ID created another card. A new container ID also opened its own incident. |
| 05.7.3 | Closing a tab and restarting the panel create no duplicates. | Passed | SQLite was closed and reopened. Event replay preserved the incident and count. |
| 05.7.4 | Reading leaves an incident open. A new failure after recovery starts another incident. | Passed | Reading over HTTP retained the active incident. A failure after confirmed recovery opened a new one. |
| 05.7.5 | Simulate confirmed recovery followed by another failure. Expect a second incident. Keep server notifications separate. Reading and signing in again leave an outage open. | Passed | Rust and HTTP verified replay, recovery, another failure and independent read state. A gap in data left the incident active. |

<a id="0714--продолжить-после-закрытия-вкладки"></a>

### [07.14 · Continue after closing a tab](https://github.com/Rabb1tof/arivo/issues/184#s-07-14)

Close the tab, lose a response and reopen the result with identical permissions.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.14.1 | Double click and reload cannot duplicate the command. | Passed | Resubmitting the same UUID returned the saved outcome. The executor logged one restart. |
| 07.14.2 | Distinguish waiting for approval from executor acceptance. | Passed | Chromium distinguished pending decision, accepted and running. A second HTTP session observed an operation in progress. |
| 07.14.3 | Two successful nodes and one unknown cannot yield an overall green result. | Passed | Two done and one unknown produced “2 of 3 · needs reconciliation”. |
| 07.14.4 | After revocation, even a direct link must deny access to the result. | Passed | The key lost write access. Opening the previous receipt by direct link was denied. |
| 07.14.5 | In a test environment, interrupt the response after command acceptance. Open the panel on a second device with the same rights. Expect one operation, one command and one result. Revocation hides details. | Passed | HTTP closed after acceptance. A second sign-in saw running then done. The list had one ID without the response body. A role change blocked a direct request. |

<a id="056--измерение-очистка-и-ограничение-роста"></a>

### [05.6 · Measure, clean up and limit growth](https://github.com/Rabb1tof/arivo/issues/184#s-05-6)

Compare measurements, preview, confirmation and result in a disposable VM.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 05.6.1 | Viewing and measuring delete nothing. | Passed | Measurements and reads recorded no deletion. Preview required separate confirmation. |
| 05.6.2 | Explain protected data when zero bytes are available. | Passed | Chromium listed protected data for a zero result and showed no deletion button. |
| 05.6.3 | After partial failure, never promise the entire preview estimate as reclaimed space. | Passed | Failure and interruption scenarios displayed no success. Actual space changes and candidate estimates remained separate. |
| 05.6.4 | An external container retains rotation settings until its source owner changes them separately. | Passed | External logs identified the driver and owner. Docker and Compose tests left limits unchanged on opening. |
| 05.6.5 | Check a browser in another time zone, controlled-clock scheduling and no deletion in report mode. Explain protection on an empty preview. Disabled rules stay off. | Passed | Verified Europe/Moscow with another browser zone, skips, reports, disabled scheduling, renewed confirmation and active file protection. |

<a id="e3--сквозная-приёмка-этапа-3"></a>

### [E3 · Stage 3 end-to-end acceptance](https://github.com/Rabb1tof/arivo/issues/184)

Verify both Compose types, limits and the route from error to alert.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| E3.1 | Exercise all of 05.4 for external and managed Compose with keyboard, mouse and touch. Check actual sources read by the executor. | Passed | Chromium covered both Compose types, API requests and export. The VM independently verified real Docker reads. |
| E3.2 | Test 0, 1, 3, 4, 5, 6 and 20 containers, a concurrent reader, quick toggles and revocation. Subscription counts return to baseline on exit. | Passed | Rust covered those source counts and a shared stream. HTTP checked 20 bounded history requests. The VM recovered the original free slot count. |
| E3.3 | Follow 502 → nearby logs → source selection → event → notification. Disk measurement and opening logs never start cleanup. | Passed | Chromium went from 502 through selected lines to events and notification with no write or cleanup. |
| E3.4 | Check desktop keyboard, phone touch and rotation. No required hover, lost selection or covered buttons. | Passed | Verified keyboard, mouse, touch, rotation and a width of 320 pixels. |
| E3.5 | Add automated checks for main outcomes and refusals, update guidance and prepare version-specific PR evidence distinguishing lab and simulated checks. | Passed | Guides and tests updated. Stage summary prepared for the combined PR. |

<a id="этап-4--185"></a>

## Stage 4 · [#185](https://github.com/Rabb1tof/arivo/issues/185)

Baseline `1595dd7`. Checks covered [intervals and denominators](../src/cpu_interval.rs), [autostart predictions](../src/startup.rs), [history and gaps](../tests/history.test.mjs). [Chromium with controlled responses](../tests/server_observation.cjs) exercised navigation, rotation, invalid and late responses, retry without writes and disconnected agents. [Live HTTP](../tests/insights_scenarios.py) compared chart readings to synthetic series in a temporary SQLite database. [Permission tests](../tests/control_scenarios.py) covered the owner, member, API and stream. [Agent connectivity](../tests/agent_scenarios.py) used mTLS and a test executor. Separate runs paired the new panel with an agent built from v0.18.1-rc.2 sources and that version’s panel with the new agent. Both directions passed connection, service status, history, stream, observer write denial and revocation. Docker unavailable and partial responses had separate checks. Reading summary, process load, two ranges and the same point three times added no inventory calls or Docker events on the test executor. On a freshly installed panel without Docker, first sign-in was followed by [three direct navigation paths](../tests/first_choice.cjs), touch navigation to a Linux service and a reboot preview. With customer agreement, three AI agents independently tested first choices on separate tasks without hints. No human usability test took place.

[The prediction test](../tests/lab_startup.py) ran on disposable Ubuntu 24.04 in QEMU without a network adapter. It used real Docker 29.1.3, systemd, an installed panel and a separate monitoring agent. The `on-failure` container did return after the first reboot. We corrected the expectation of an unconditional stop. On the second run, control container `no` stayed stopped, with `always` and `on-failure` running. The socket was active and its service stopped without a client. Panel, agent, timer and timer-activated service were active. The new boot ID was verified. Exit code 0. No production machine rebooted.

Review fixes covered clipped desktop header buttons, returning to a list with an unrelated filter, recent measured seconds falling into a gap, losing an incomplete minute, comparing different minutes of equal duration and treating older agent intervals as reliable. Added checks for CPU counter reset while preserving memory history, changed core count, absent Docker, role visibility and activators. Repeated formatting and Clippy after fixes, plus 746 regular Rust tests, 38 Node tests, 54 automation scenarios, 37 permission checks, 15 agent cases, 35 HTTP, 63 maintenance and 10 diagnostics. Eight specialized Rust cases run separately. On Windows, the disposable OpenSSH key used a dedicated owner-only temporary folder. On Linux, standard permissions passed. Navigation from preview to a service and refusal on a replaced Docker ID were checked separately. Copying commands excludes the invitation itself.

Local LLVM measurement combined regular tests, API, mTLS and 74 profiles from an installed panel and executor with real Docker. Counters ran for 54 of 54 added or changed Rust function declaration lines in #182–185. Across the app, 2,251 of 2,538 functions were called locally. This is partial installation coverage. Full CI enforces the final threshold.

On a separate temporary panel with a local x86_64 build, SQLite contained 10 minutes of data for 2,048 services. Across 25 one-minute and 100 ten-minute requests, each response returned the top 24 values in descending order without extra subscriptions. For 20,480 records, p95 ranged from 45.83 to 58.28 ms across four sets of 25 requests. The WSL measurement covered only interval reads against synthetic data.

**x86_64 size at this stage.** Local static `musl` build, `release` profile, Rust 1.100.1, no dynamic dependencies. The `gzip -n -9` archive was 12,118,095 bytes and the executable 26,505,648 bytes. A local v0.18.1-rc.2 baseline under identical conditions measured 11,903,653 and 26,042,800 bytes, an archive increase of 214,442 bytes. Published v0.18.1-rc.2 measured 11,902,950 and 26,014,128 bytes. Verified extraction, HTTP and 100 stream open/close cycles without lingering subscribers. The separate LLVM installation copy used 65,562,280 of 67,108,864 bytes.

**ARM64 at this stage.** The same local cross-build environment with musl, Clang and rust-lld produced 11,148,626 gzip bytes and 22,420,320 extracted bytes for the baseline, and 11,345,422 and 22,810,848 after #185. Neither version could start a password verification subprocess under qemu-user. Both were retested in full Ubuntu 24.04 ARM64 guests under QEMU without network adapters. Activation, HTTP, history, stream, code reuse prevention and sign-out passed. #185 also checked CPU consumer history selection. Native builds and publication have separate CI checks.

**Monitoring cost.** One offline QEMU TCG VM with Ubuntu 24.04, 4 vCPUs and 4 GiB, the same monitored container and one browser instance per run. Builds from v0.18.1-rc.2, #184 and #185 were prepared separately with Rust 1.100.1, GNU, dev profile, incremental compilation off and symbols stripped. This comparative lab does not predict production VPS consumption. Before testing we verified distinct executable SHA-256 values (`348f59ad1032`, `53dc3ade0a4c`, `6bc2e9b81fba`), then rechecked checksums and each installed copy against its own build inside the guest. An earlier intermediate sample was discarded after identifying reuse of a Cargo binary.

Each [measurement](../tests/lab_panel_cost.cjs) lasts at least 134 seconds per mode. The check verifies the panel PID stays the same. CPU is the difference in user and system process ticks divided by CLK_TCK. RSS shows start and end. Docker counts CLI invocations and executor counts the NAccepted increase on arivo-broker.socket. Background polling can fall on a window boundary. Figures cover only the panel process, excluding the browser, agent, Docker and separate executor.

| Build | Mode | Interval, s | CPU seconds | One core | RSS, KiB | Docker | Executor | Docker commands |
|---|---|---:|---:|---:|---:|---:|---:|---|
| v0.18.1-rc.2 | Idle | 134.26 | 0.95 | 0.71% | 49496 → 49552 | 5 | 10 | info × 4, ps × 1 |
| v0.18.1-rc.2 | Overview | 134.27 | 2.13 | 1.59% | 51060 → 51112 | 5 | 12 | info × 4, ps × 1 |
| v0.18.1-rc.2 | Chart | 135.99 | 1.73 | 1.27% | 51112 → 51364 | 5 | 11 | info × 4, ps × 1 |
| After #184 | Idle | 134.27 | 0.83 | 0.62% | 51840 → 51992 | 11 | 11 | info × 6, ps × 2, inspect × 2, events × 1 |
| After #184 | Overview | 134.25 | 2.07 | 1.54% | 53932 → 54072 | 8 | 11 | info × 5, ps × 1, inspect × 1, events × 1 |
| After #184 | Chart | 134.18 | 2.16 | 1.61% | 54076 → 54160 | 8 | 11 | info × 5, ps × 1, inspect × 1, events × 1 |
| After #185 | Idle | 134.33 | 1.24 | 0.92% | 51708 → 51844 | 16 | 17 | info × 7, ps × 3, inspect × 3, events × 3 |
| After #185 | Overview | 134.23 | 2.01 | 1.50% | 53516 → 53732 | 8 | 13 | info × 5, ps × 1, inspect × 1, events × 1 |
| After #185 | Chart | 134.18 | 1.84 | 1.37% | 53756 → 53984 | 8 | 11 | info × 5, ps × 1, inspect × 1, events × 1 |

Both open-page intervals after #184 and #185 involved eight Docker calls versus five at baseline. Listing now also involves identifying the engine, reading details in batches and reading events. Idle #185 recorded three ps calls versus one at baseline, so the difference includes different numbers of inventory passes. We did not measure what caused each wake-up. Executor call counts matched across all three chart builds. For Overview, #185 recorded 13 versus 12 at baseline. Across the three intervals, final RSS for #185 was 2,292–2,620 KiB above baseline. In separate controlled executor checks, opening Overview and selecting chart points added no Docker calls. One interval per mode cannot establish a speed change.

<a id="072--подключить-сервер-с-работающими-сервисами"></a>

### [07.2 · Connect a server with running services](https://github.com/Rabb1tof/arivo/issues/185#s-07-2)

Check test agent connection and unchanged services during inspection.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.2.1 | A disconnected agent stays marked offline. | Passed | After mTLS disconnect the panel showed disconnection and time of last exchange by its own clock. On replacement, the old channel left the new entry unchanged. |
| 07.2.2 | System services remain visible without Docker. | Passed | An offline VM without Docker showed Linux services and opened arivo.service by touch. Separate mTLS checks covered Docker failure. |
| 07.2.3 | On a node with occupied ports, existing websites stay unchanged. | Passed | IDs, PIDs, 127.0.0.1:18080, state and mounts of site and background jobs matched before and after connecting the disposable VM. |
| 07.2.4 | Go to containers preserves the selected VPS. | Passed | Chromium requested services specifically from watch. Checked the full list, standalone containers, groups and clearing the previous search. |
| 07.2.5 | On a running VPS, check monitoring-only connection, absent Docker and a partial response. Preserve the list, ports and app settings. Reopening the wizard issues no new code without a request. | Passed | The VM covered active apps and monitoring. mTLS also covered Docker failure and partial results with port 8080. Listing caused no extra collection. Opening the form twice issued no code. Commands and invitation are copied separately. |

<a id="061--что-происходило-в-момент-пика-cpu"></a>

### [06.1 · What happened at a CPU peak?](https://github.com/Rabb1tof/arivo/issues/185#s-06-1)

Reproduce a peak, interval changes and history gaps.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 06.1.1 | Switching 1 h → 6 h reveals different intervals and calculation methods. | Passed | The same instant covered 10 s and 60 s respectively. Bounds, time zone, percentages and averaging method were visible. |
| 06.1.2 | Current process load cannot substitute for a historical reading. | Passed | A test service currently using 99% stayed out of the results. Current project readings remained separate. |
| 06.1.3 | Avoid counting both child container and parent group. | Passed | Project and service contributions were kept separate. Verified exclusion of the aggregate row and the top 24 limit. |
| 06.1.4 | Explain the limits of incomplete history. | Passed | SQLite and HTTP checked different minutes with equal duration, gaps and different series lengths. Checked counter reset, boot change and core count change. An unknown legacy agent interval remained unknown. |
| 06.1.5 | Generate a synthetic short peak and gap. On 1 h and 6 h charts, verify labels, aggregates and absence of invented consumers during missing history. | Passed | Synthetic readings showed 12.5% and 1.4% on scale change. No request in the gap or current services without history. The open minute’s reading persisted. History linked to events at the chosen instant. |

<a id="062--сколько-ресурсов-расходует-arivo"></a>

### [06.2 · How many resources does Arivo use?](https://github.com/Rabb1tof/arivo/issues/185#s-06-2)

Measure comparable CPU, RSS and invocation counts in three modes on one fixture.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 06.2.1 | 2 of 240 gives 0.83%, 60 of 240 gives 25%. | Passed | Rust, SQLite and Node measured 0.83% of server and 3.33% of one core for 2 CPU-seconds and 25% of server for 60 CPU-seconds. |
| 06.2.2 | Separate nodes never count the same agent twice. | Passed | Local identified one panel process and watch one agent process, without adding the other node’s readings. |
| 06.2.3 | Unknown usage displays a dash while measured zero stays zero. | Passed | Chromium kept measured zero at 0% and used a dash when a counter was absent. Rust checked reversed and missing ticks. |
| 06.2.4 | Missing details never imply a cause. | Passed | An executor without a measurement in that interval explicitly showed no data and made no claim about the cause. |
| 06.2.5 | Simulate 2 CPU-seconds and 60 CPU-seconds in a minute on four vCPUs. Confirm the example calculation and no duplicate count of shared processes. Avoid retrospective claims when history is off. | Passed | Simulated tick differences over 60 s for one process on 4 vCPUs. Chromium verified core percentage conversion. Disabled history omitted previous consumers. |

<a id="073--что-запустится-после-перезагрузки"></a>

### [07.3 · What starts after reboot?](https://github.com/Rabb1tof/arivo/issues/185#s-07-3)

Compare predictions with a reboot of an isolated VM.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.3.1 | Distinguish running disabled and stopped enabled services. | Passed | In the guest, sample-off was active and disabled. Sample-on was stopped and enabled. After boot, the former stopped and the latter became active. |
| 07.3.2 | Identify timers and sockets as activation mechanisms. | Passed | After the boot ID changed, sample-by-time.timer and sample-fd.socket were active. The timer service ran and the socket service stayed inactive with no client. |
| 07.3.3 | Unknown modes show “Needs review”. | Passed | Unknown mode, missing service, unverified engine or old agent left recovery unconfirmed. |
| 07.3.4 | Opening the summary starts no services. | Passed | Service states and container IDs, PIDs, data and ports matched before and after preview. Chromium checked opening a card, returning, warning on replacement ID and no server-reboot. |
| 07.3.5 | Compare a running autostart-disabled service, stopped autostart-enabled service, timer service and `on-failure` container. Reporting leaves configuration intact and sends no reboot. | Passed | Conditional on-failure resumed in both runs. In the control run always started and no stayed stopped. All IDs remained. Boot results for enabled and disabled matched systemd. |

<a id="071--найти-действие-привычными-словами"></a>

### [07.1 · Find an action using familiar words](https://github.com/Rabb1tof/arivo/issues/185#s-07-1)

Test search and navigation by role, keyboard and touch.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.1.1 | Update Arivo opens the highlighted panel and agent update section. | Passed | Enter and touch in Chromium focused the Panel and agents heading. Repeated navigation through About with the same URL also passed. |
| 07.1.2 | Labels identify the purposes of an SSH key and a Git key. | Passed | Linux key led to user selection, Git repository key to address input. API and MCP keys had their own labels. |
| 07.1.3 | If search is extended, “panel update” and “update Arivo” reach the same section. | Passed | Three independent participants chose correctly on their first attempts. The condition for extending search was unmet. Direct links were retained without a separate index. |
| 07.1.4 | Opening a result changes nothing and reveals no unauthorized objects. | Passed | No installation or key creation requests were sent. The observer had no write actions. A restricted member lacked the quick actions bar. |
| 07.1.5 | Give a new user three tasks without hints. Find panel updates, a user’s SSH key and a repository key. Record first choices and missteps. Extend search only if labels and direct links fail. | Passed | With customer agreement three independent AI agents performed this test in place of a person. Each received only a 360 × 780 mobile screen and one task without hints. First choices were Update Arivo (95, 147), Linux user SSH key (264, 147) and Git repository key (95, 201). Chromium replayed the exact touches. Focus landed respectively on the heading, access action and address field. Wrong turns 0 of 3. No writes occurred. |

<a id="e4--сквозная-приёмка-этапа-4"></a>

### [E4 · Stage 4 end-to-end acceptance](https://github.com/Rabb1tof/arivo/issues/185)

Compare two builds and verify state before and after booting the VM.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| E4.1 | Open a new node, switch immediately to another and await the first node’s late reply. Keep history and state distinct. | Passed | The delayed local cpu-interval response was released after selecting watch. The new node card showed no local details. |
| E4.2 | Measure idle, overview and chart on the same fixture before and after. Include interval, CPU, RSS, Docker calls and executor invocation count. | Passed | One four-vCPU VM, one container and one installation. Measured duration, panel CPU time, RSS and differences in Docker and executor socket counters. See results table. |
| E4.3 | Reboot only a disposable VM. Compare panel, agent, systemd and Docker predictions to actual results. Preview alone restarts nothing. | Passed | Disposable offline Ubuntu with a real boot ID change. Compared the panel, separate monitoring agent, Docker, sample systemd services and activators to predictions. Exit code 0. |
| E4.4 | Check desktop keyboard, phone touch and rotation. No required hover, lost selection or covered buttons. | Passed | Checked mouse, Enter, arrows and touch. Buttons visible at 320, 360 and 1366. Rotation 360 × 780 → 780 × 360 retained the interval. |
| E4.5 | Add automated checks for main outcomes and refusals, update guidance and prepare version-specific PR evidence distinguishing lab and simulated checks. | Passed | Updated diagnostics.md, operations.md, servers.md and tests/README.md. The report separates controlled responses, live APIs, mTLS and installed panel. |

<a id="этап-5--186"></a>

## Stage 5 · [#186](https://github.com/Rabb1tof/arivo/issues/186)

Baseline `dd6fc05`. [Real HTTP and MCP](../tests/control_scenarios.py) checked the diagnostics profile with temporary panels and a test executor. In a [live browser](../tests/delegation_browser.cjs), the owner verified the example before key creation and permissions afterward. The [mTLS agent](../tests/agent_scenarios.py) received only authorized calls. Controlled responses also covered [two servers](../tests/connection_usage.cjs), [plan and backups](../tests/launch_impact.cjs), [first step and DNS](../tests/first_step_dns.cjs), including failure, timeout, target change and rotation.

Disposable offline Ubuntu 24.04 VMs without network adapters ran Docker 29.1.3 and Compose 2.40.3. We used synthetic data and temporary [HTTPS Git](../tests/lab_git.py), [SSH](../tests/lab_ssh_git.py) and [registry](../tests/lab_registry.py) providers. Mobile Chromium on the installed panel checked public Git, a shared Gitea connection and a separate SSH key on a nonstandard port. Switching branches after editing preserved IDs and PIDs. [On Compose launch](../tests/lab_deploy.py), plans and confirmations matched across panel, HTTP and MCP. A guest resolver with local A and AAAA records and an occupied external proxy port were tested separately from live public DNS. Certificate unavailability was checked. Successful TLS and HTTP 502 used controlled responses. No data was transferred to a production database. Full IDs identified two real restic backups, an isolated restore of the first and an unverified second. WSL also passed [test S3 over HTTPS and SFTP](../tests/backup_providers.py), including index reconstruction.

Review fixed stale hints on release change, partial responses during connection replacement, unverified trust in volume names, display of original port record fields and repeated index reads for inaccessible archives. Network templates check their own files in read-only mode separately from data volumes. Old agents lacking a plan cannot apply changes. Fixes were rechecked. Updated [deployment](deploy.md), [permissions](automation.md), [backups](backups.md), [templates](templates.md) and [domains](domains.md).

An isolated installation deployed Redis 8.8.6 Alpine from the catalog (public Docker Hub image, manifest `sha256:4b830f6ad71812b89ad3b7763b41db50258020b466deed3be33cfd60b40a0180`). Mobile Chromium with rotation and a new keyboard-driven desktop session showed one installation without the original password or repeated launch. The app port stayed local. Access removal at a real external provider and production servers were outside the test.

The final restic-enabled rerun included 753 regular Rust tests, with 8 assigned to separate environments. Temporary catalog signing, Compose rendering and local backup provider tests also passed. Checked 41 Node tests on Windows and Linux, 54 automation scenarios, 38 access tests, 15 agent, 35 HTTP, 63 maintenance and 11 diagnostics. Both Chromium groups, Clippy and formatting passed. The Telegram simulation was fixed to retain a pending message across a test client restart. The lost-response variant passed 20 consecutive times. CI checks complete function coverage.

The local static x86_64 musl release build passed activation, history and stream reads, sign-in replay verification and sign-out. Size was 12,218,530 gzip bytes and 26,698,160 extracted bytes. The ARM64 cross-build measured 11,442,452 and 22,980,064 bytes respectively. It was checked for architecture, static linking, version under QEMU and byte equality after extraction. The LLVM installation copy used 66,071,552 of 67,108,864 bytes. These are separate builds. CI verifies prerelease files separately after build and publication.

In the long Git series a test expected an update to a skipped branch when HTTP 202 replaced an immediate result. The test node journal had one deployment entry for the selected instance. The excluded branch remained untouched. Fixed [outcome checking](../tests/lab_git.py) and added a [regression for a deferred reply](../tests/test_ci_fixtures.py). Replay must return a receipt. A change to the skipped branch fails verification. The entire Git case was rerun on a static build in a VM with a previously verified Caddy archive. Signed requests, branch skips, separate rollback, revision changes, rejection of a Dockerfile change before build and redaction of failed build output passed. Exit code 0. After correcting the test, all seven fixture scenarios were rechecked and the 41 items reviewed.

<a id="077--профиль-диагностики-для-api-и-mcp"></a>

### [07.7 · Diagnostics profile for API and MCP](https://github.com/Rabb1tof/arivo/issues/186#s-07-7)

Compare browser, API and MCP authority and actual responses on one node.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.7.1 | The same key has matching API and MCP scope. | Passed | In control_scenarios one key saw only shop:prod and identical metrics through HTTP and MCP. Neighboring project data stayed hidden. |
| 07.7.2 | Full documentation leaves permissions unchanged. | Passed | Full OpenAPI displayed lifecycle but invoking it under that profile was denied. delegation_browser checked key reads through both interfaces. |
| 07.7.3 | Reading logs needs a separate grant. | Passed | Reads failed without permission. Enabling it authorized only docker:shop logs. Download and restart stayed unavailable. |
| 07.7.4 | Revocation denies the next request. Previewing permissions executes no action. | Passed | Preview left the key list and executor command records empty. The first request on both interfaces after revocation returned HTTP 401. |
| 07.7.5 | For one scope check accessible status, denied logs, another node and denied writes via API and MCP. Log read access alone permits neither writes nor access to another project. | Passed | Compared status, history, reads and exports, unrelated targets and nodes, restart and a scope change. The test executor recorded two reads of the correct ID and no writes. |

<a id="078--где-используется-подключение"></a>

### [07.8 · Where is a connection used?](https://github.com/Rabb1tof/arivo/issues/186#s-07-8)

Verify connection dependencies and failure on unreachable targets.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.8.1 | An invalid replacement token preserves working access. | Passed | The VM exercised three values in sequence for Git and registry. The invalid one failed and only the old connection worked until explicit confirmation. Reads with the new token passed after switching. |
| 07.8.2 | A single-repository connection never appears as shared. | Passed | lab_git created an SSH key with no reuse across repositories. Controlled account_browser checked separate lists. |
| 07.8.3 | Unavailable node results are unknown. | Passed | connection_usage showed Unchecked for unavailable Observer and a timeout on Edge. The latter blocked replacement. |
| 07.8.4 | Revocation explains what remains at the provider. | Passed | Before deletion the UI explained separately how to revoke the token or public key at the provider. A trial request preserved the saved assignment. |
| 07.8.5 | Have two nodes return success and timeout. Avoid global success. An invalid replacement key preserves the old assignment. Removing a panel reference never implies provider revocation. | Passed | Chromium used two instances on the first node, one on the second, a schedule and auto-deploy. Failure prevented switching. After recheck and confirmation a lost response remained uncertain. Rust covered expiry, cancellation and concurrent changes to the connection and targets. |

<a id="0710--приватный-git-без-догадок-о-типе-ключа"></a>

### [07.10 · Identify the right credential for private Git](https://github.com/Rabb1tof/arivo/issues/186#s-07-10)

Test a Git provider with different connection methods and synthetic secrets.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.10.1 | Public projects need no mandatory authentication form. | Passed | Mobile Chromium on the installed panel verified public Git over HTTPS without a connection. Reading public sources created no key. |
| 07.10.2 | A single-project HTTPS URL leads to the correct key and repository page. | Passed | account_browser and source_links checked the path from HTTPS to a dedicated SSH key and that repository’s settings. lab_ssh_git read with the new executor key. |
| 07.10.3 | GitLab, Gitea and Forgejo retain correct prefixed addresses. | Passed | source_links checked installation base path, subgroup, custom port and prefix preservation for all three. |
| 07.10.4 | Verification of node A’s key cannot verify access on B. | Passed | In connection_usage, permission to read main on one node left the second unverified. Checked again on the second node and compared revisions. The VM tested a full commit, a branch and unknown branch rejection. |
| 07.10.5 | Test GitHub, custom Git with a nonstandard path and a public source. Preserve the draft after visiting the provider. Access failure on node two must leave node one’s result visible. | Passed | A GitHub-compatible test API ignored unrelated addresses. The installed fixture covered public Git, shared Gitea and a dedicated SSH key through rotation. Returning preserved server and URL. |

<a id="0712--что-изменит-следующий-запуск"></a>

### [07.12 · What changes on the next launch?](https://github.com/Rabb1tof/arivo/issues/186#s-07-12)

Check the plan, input changes and rejection of expired confirmation.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.12.1 | Show volume replacement before shutdown. | Passed | In lab_deploy the change from data:/data to another volume appeared in the plan. Without confirmation direct launch failed. IDs, PIDs and mounts stayed intact. |
| 07.12.2 | Secrets stay out of HTML, API, MCP and exports. | Passed | Rust checked redaction of environment values, command arguments and free text in a port entry. VM plans matched in panel, API and MCP without the synthetic marker. The journal and failed build export omitted the tested value. The diagnostics key lacked export access. |
| 07.12.3 | An old revision’s draft cannot apply to a new one. | Passed | In lab_git a branch change after review blocked first launch in three modes. On the installed panel, moving Git after reviewing an edit invalidated the plan and kept IDs and PIDs. Separate checks covered variable changes and container renaming. |
| 07.12.4 | Return from comparison to editing without changing the current instance. | Passed | In launch_impact, cancellation and revision changes preserved the entered version and cleared readiness. A partial response from an earlier agent hid the apply button. |
| 07.12.5 | Check command, mount, image and variable changes and an empty difference. Old approval cannot launch after branch changes. | Passed | In lab_deploy, an empty plan had no entries. A permitted update covered command, image and variable. A legacy direct call and preview both rejected an image-defined anonymous volume. Verified actual volume, write mode and stale inputs. |

<a id="0713--последняя-копия-и-проверенное-восстановление"></a>

### [07.13 · Latest backup and verified restore](https://github.com/Rabb1tof/arivo/issues/186#s-07-13)

Compare exact snapshot and restore receipt with actual data.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.13.1 | Distinguish a recent unverified backup from a previously verified one. | Passed | The VM restored the first encrypted snapshot in isolation. After a second backup, latest pointed to its unverified new ID while tested retained the first ID. |
| 07.13.2 | A successful start alone cannot confirm full data recovery. | Passed | In launch_impact, services started without data confirmation received no green marker. Rust checked fingerprint, release and installation lineage. |
| 07.13.3 | An incomplete index preserves accessible snapshots. | Passed | A restic test damaged the end of the index. The readable prefix remained visible. Full reconciliation was blocked until repair. Viewing a missing archive never created it. Future dates and uncertain history were excluded from successful checks. |
| 07.13.4 | A repeated check uses the original ID. | Passed | The shortcut used the full original snapshot ID, repository, instance, lineage and release. A release mismatch blocked the test. |
| 07.13.5 | Check an older verified snapshot, a fresh one, partial index read and incomplete verification. A test shortcut leaves the production database unchanged. | Passed | During temporary archive unavailability in the VM, previous markers remained without promising successful recovery. Chromium separated verification and transfer instructions, with no production DB writes. Separate tests restored and reread from temporary S3 and SFTP. |

<a id="0715--что-делать-после-установки-из-шаблона"></a>

### [07.15 · Next steps after template installation](https://github.com/Rabb1tof/arivo/issues/186#s-07-15)

Exercise first launch and reopening, and verify sensitive data stays hidden.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.15.1 | Each selected template has a useful next step or explains a limitation. | Passed | All 24 descriptions were reviewed. Docker Compose accepted every configuration. Checked core actions for web apps, local panels, VPN, databases and background tasks. |
| 07.15.2 | Reviewing a new revision never restarts the instance. | Passed | Installed catalog Redis 8.8.6. Revision and data were visible. Inspecting settings preserved ID, PID and volume. The simulation hid stale details of a different release or revision. |
| 07.15.3 | Reopening a card cannot reveal a one-time secret. | Passed | In two independent installed-panel sessions the Redis password marker was absent from HTML, project, backup and template responses and the journal. Both saved password fields were blank. |
| 07.15.4 | A bot offers process checks and a VPN links to clients. | Passed | Keyboard navigation opened process diagnostics for a bot and clients for Outline. For Adminer only the local address after an SSH tunnel was copied. |
| 07.15.5 | Open the card after installation and again on another device. Expect current status, no old one-time data and a reissue route for authorized users. | Passed | The VM covered phone sign-in, rotation and another sign-in with desktop keyboard. The instance stayed the same and the card sent no writes. Simulation covered readiness changes and client access with different permissions. |

<a id="0716--проверить-dns-и-понять-следующий-шаг"></a>

### [07.16 · Verify DNS and find the next step](https://github.com/Rabb1tof/arivo/issues/186#s-07-16)

Check DNS responses, proxy variants and the next available action.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 07.16.1 | Copy distinct correct names for the zone apex and a subdomain. | Passed | Copied app for a subdomain and @ for the apex. With no zone the full name is suggested. Nested zones and invalid suffixes were checked. |
| 07.16.2 | Show an extra AAAA even with a correct A. | Passed | Both records were visible. The guest resolver returned 192.0.2.10 and 2001:db8::20 from test hosts entries. |
| 07.16.3 | An IP difference alone cannot mark a proxied domain broken. | Passed | The test proxy port was occupied in the VM. Checking preserved the route and left the expected IP unknown. Chromium explained external proxies and CDNs. |
| 07.16.4 | Matching DNS never proves TLS readiness. | Passed | TLS stayed unverified after a DNS match. Separate checks distinguished a missing certificate, 502 with working TLS and HTTP success. |
| 07.16.5 | Check subdomain, apex, external proxy, divergent A and AAAA, DNS failure and missing certificate with correct records. Copying neither changes records nor requests a certificate. | Passed | Checked apex and subdomain, no response, automatic address change, manual entry, retry and rotation. Copying preserved request counts. The VM rejected an unrelated domain and old release. |

<a id="e5--сквозная-приёмка-этапа-5"></a>

### [E5 · Stage 5 end-to-end acceptance](https://github.com/Rabb1tof/arivo/issues/186)

Exercise Git, preview, readiness, domains and recovery with different permissions.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| E5.1 | On test providers check public Git, private repository with a dedicated key and access through an existing connection, including mobile. | Passed | Mobile Chromium on the offline installed panel passed all three options against test providers. A test HTTPS server separately checked GitHub API version, list and exact commit. |
| E5.2 | Compare browser, API and MCP permissions for one user and scope. Viewing an example executes no command. | Passed | In delegation_browser the test owner compared the example to actual key permissions. The VM compared launch plans for one instance in the panel, HTTP and MCP and rejected an unrelated scope. |
| E5.3 | Test image-only change, volume conflict, stale revision, first template sign-in and a domain behind an external proxy. | Passed | The VM allowed an image change with the same volume. Unverified storage and stale revision blocked updates. Checked the first Redis step across two sessions and an external proxy domain separately. |
| E5.4 | Use synthetic secrets. Keep their values out of HTML, check responses, logs, errors and reports. | Passed | No synthetic markers appeared in HTML, errors, verification reports, logs, public descriptions, HTTP or MCP. Checked active, replacement and rejected connections. |
| E5.5 | Check desktop keyboard, phone touch and rotation. No required hover, lost selection or covered buttons. | Passed | Keyboard and mouse on desktop. Touch at 320 × 680, 360 × 780 and 360 × 800, landscape rotation and back. Verified absence of overlap, server, revision and snapshot selection and reentry. |
| E5.6 | Add automated checks for main outcomes and refusals, update guidance and prepare version-specific PR evidence distinguishing lab and simulated checks. | Passed | Five guides and test map updated. Results separate actual installation, local API and simulation. The final VM run with Git, system services and Docker exited 0. Final SHA and CI runs belong in the combined PR. |

<a id="этап-6--187"></a>

## Stage 6 · [#187](https://github.com/Rabb1tof/arivo/issues/187)

Baseline `4fc6418`. [File reconciliation](../src/compose_bundle.rs) accesses only the selected directory. Temporary files covered read denial, target changes, symbolic and hard links, unknown format, missing variable and inactive profile. An exact local commit was checked before and after Git packing. [Docker comparison](../src/compose_inventory.rs) accounts for actual mounts and values on the node. Reports exclude sources, environment and diagnostic output. Interpolated resource names are hidden. Checked mismatched internal and published ports.

[Temporary HTTP panels](../tests/automation_scenarios.py) and [mTLS agents](../tests/agent_scenarios.py) were tested with a controlled executor. Cases included local permission revocation, node substitution, monitoring mode, owner access and unavailability to API keys and MCP. A [browser using controlled responses](../tests/compose_link.cjs) covers keyboard, mouse, touch, rotation, server switching, earlier versions, lost responses and avoiding false confirmation when the list is unavailable. Reading a plan again after disconnect returns to that plan.

The [installation lab](../tests/lab_compose_link.py) used disposable Ubuntu 24.04 VMs without network adapters, Docker 29.1.3 and Compose 2.40.3. In a separate run from opening the group through unlinking, actual executor commands were 7 compose config, 20 container inspect, 7 image inspect, 7 network inspect, 13 volume inspect, 25 info, 23 ps and 9 events. Background monitoring was active. Containers, data, files and routes were verified separately. Linking adds only a management record and draft. You can inspect and cancel the first plan. No managed launch of the external project occurs because its writable layer and backup remain unconfirmed.

Two additional installations were tested through Chromium on VMs. One used real responses without interception. The other deliberately omitted a permissions block from the initial server list response. The follow-up permission request and all other operations used the actual panel and executor. Both passed phone selection and linking after rotation, access to the same card from Projects and Services, draft, plan review and cancellation, and keyboard unlinking. Comparison afterward confirmed the previous IDs, PIDs, networks, volumes and state. An earlier run under load timed out while awaiting confirmation. On repeat, API results and browser actions were checked separately. The original timeout’s cause remains unknown. The temporary measurement scenario was also corrected for tab addresses and static files.

Review found and fixed problems reading pinned files, replacing sources between checks, displaying interpolated resource names, stale membership, internal ports and recovery after lost replies. The first snapshot after installation sometimes lacks permissions. The panel now requests them from the selected executor. A repeat Chromium run revealed unnecessary HTTP 400 responses on panels without executors. The local server response now indicates executor connectivity, so absent executors trigger no permission request. Both cases have checks. Reverification passed Chromium with regular and instrumented programs, screens 320×680 and 680×320, 35 HTTP tests, 55 automation, 38 access, 16 agent, 64 maintenance, 11 analytics, 764 regular Rust tests, 41 Node.js, Clippy, actionlint, ShellCheck and 38 CI infrastructure tests. Eight specialized Rust cases require separate environments. The official v0.18.1-rc.2 binary was tested as an agent with the new panel and as a panel with the new agent. Older agents allowed project reads before and after rejecting link commands.

The local LLVM check added 269 profiles from a disposable VM. Counters ran for 54 of 54 function declarations in new Compose modules. Across the app this set called 2,334 of 2,629 functions. Other installation scenarios run separately in full CI. The installation coverage copy measured 65,657,064 bytes at last recheck, within the 67,108,864 limit.

Release musl builds used the same local environment. On x86_64 from baseline to #187, the gzip archive grew from 11,903,653 to 12,360,837 bytes and the executable from 26,042,800 to 27,025,840 bytes. On ARM64 the archive grew from 11,148,626 to 11,569,245 bytes and the executable from 22,420,320 to 23,238,624 bytes. Both architectures passed extraction, exact byte comparison and the version command. x86_64 also passed activation, history, streaming and sign-out. These are intermediate sizes before version preparation and publication.

<a id="081--найти-yaml-и-окружение-на-сервере"></a>

### [08.1 · Locate YAML and environment files on the server](https://github.com/Rabb1tof/arivo/issues/187#s-08-1)

Check six source variants, file order and discrepancies with running Docker.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 08.1.1 | A volume conflict blocks linking while services stay online. | Passed | YAML specified an empty volume in place of the mounted one. Reconciliation reported conflict without confirmation. No volume was created and control records remained. |
| 08.1.2 | File override order affects reconciliation and plan approval. | Passed | Two YAML and two interpolation files were accepted in the original order. Reordered YAML with the previous receipt was rejected. Reversed environment files showed a difference. |
| 08.1.3 | Undefined variables differ from empty strings. | Passed | Rust distinguished absent values, empty assignments, escaping and explicit defaults. In the lab, removing or emptying `.env` failed comparison with a running service. |
| 08.1.4 | Preview preserves IDs, networks, volumes and original container states. | Passed | The VM compared IDs, mounts, status and start time. The project’s Docker event list stayed empty throughout reconciliation and linking. |
| 08.1.5 | Check all six variants, including read denial and multiple candidates. Preserve data on unknown format version, external include or missing source. Listing alone never reads environment files. | Passed | All six rows checked. Additional cases included two candidates, read denial, relocation, include, unknown version and source after stdin. inotify recorded no YAML or environment opens during listing. |

<a id="082--взять-под-управление-без-пересоздания"></a>

### [08.2 · Manage a project without recreation](https://github.com/Rabb1tof/arivo/issues/187#s-08-2)

Compare system objects through linking, races, retries, cancellation and unlinking.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| 08.2.1 | IDs, PIDs, startup time, mounts, networks, data and state match before and after. Stopped services stay stopped. | Passed | Verified two replicas, running site, completed task and stopped service. IDs, PIDs, start times, restart counts, networks, volume, directory and records matched. |
| 08.2.2 | Double click, concurrent request and lost reply leave one link. | Passed | Two independent sessions, a disconnected request, replay with the same ID and UI double click left one stored link. A read recovered the response. |
| 08.2.3 | Changed files, IDs or volumes require fresh reconciliation and invalidate the apply plan. | Passed | Replacement through rename invalidated the plan even with identical bytes. A new physical volume name or replaced replica blocked confirmation. |
| 08.2.4 | Before first apply, unlinking removes only the management association without deleting data or live resources. | Passed | Unlinking removed the project record and draft. Old receipts could not revive the link. Files, commands, containers, data and independent permissions stayed intact. |
| 08.2.5 | Link a running project with two replicas, a completed job, shared volume and host directory. Repeat after disconnect, ID change and file replacement. Open and cancel the first edit plan and unlink. Without apply, no container restarts. | Passed | The installed panel covered disconnection, changed source, ID replacement, image and replica count plan, cancellation and unlinking without restart. The test itself replaced a replica externally after the control interval. |

<a id="e6--сквозная-приёмка-этапа-6"></a>

### [E6 · Stage 6 end-to-end acceptance](https://github.com/Rabb1tof/arivo/issues/187)

Compare Docker calls, files, identity, status and data before and after each step.

| Item | Expected result and conditions | Status | Evidence or remaining work |
|---|---|---|---|
| E6.1 | Record Docker calls in isolation. Search, reconciliation, linking, replay and unlinking must issue no commands changing Docker or sources. | Passed | A separate VM executor logged only info, ps, events, inspect and compose config. Inodes, modification times and SHA-256 confirmed no source rewrites. |
| E6.2 | Compare IDs, PIDs, start times, restarts, status, IP, port bindings, networks, physical volumes, directories, test data, files and routes. Completed tasks stay stopped. | Passed | Checked NetworkSettings with IP, ports, mounts, PID, ID, restart counters, start times, both data records, task status, domains and Git rules. |
| E6.3 | Check lost replies, two concurrent owners, replica replacement, a new file at the old path and concurrent Git changes. Expect one link or none, without unsolicited apply. | Passed | Two owners and a lost response left one entry. A replaced container, commit on the reviewed HEAD or new inode at the previous path invalidated reconciliation. No new launches. |
| E6.4 | Navigate from Projects and Services to one card and unlink without stopping before the first managed apply. | Passed | One link appeared in Projects and the Services group. Both opened the same card. Unlinking preserved original objects. |
| E6.5 | Before first apply, review backup requirements, downtime, writable layer, migration and rollback limits separately. Stop before downtime on an uncertain target. | Passed | A separate plan listed IDs, image, replicas, command without values, networks, ports and data. Backup and writable layer were unconfirmed. Downtime, migration and rollback limits were visible. No launch from the plan. |
| E6.6 | Check desktop keyboard, phone touch and rotation. No required hover, lost selection or covered buttons. | Passed | Checked keyboard and mouse, touch, rotation retaining selection, return to project and a node change with a delayed response. No horizontal scroll at 320 or 360 pixels. |
| E6.7 | Add automated checks for main outcomes and refusals, update guidance and prepare version-specific PR evidence distinguishing lab and simulated checks. | Passed | Added Rust, API, mTLS, browser and installation cases. Updated operations, deployment, backup, migration and permissions guides. The stage description records the baseline and lab versions. The final SHA and CI belong in the combined PR. |

<a id="ssh--уведомления-по-узлам"></a>

## SSH · Per-node notifications

Baseline `7b0deaf`. Retained per-server enablement, explicit external delivery selection and polling intervals. Delivery latency changes are outside this stage.

| Item | Expected result | Check and outcome |
|---|---|---|
| SSH.1 | The bell lists selected events for each server. Configuration needs no Fail2ban status read. | [Chromium](../tests/ssh_protection_browser.cjs) with controlled responses. Six servers including an old agent, offline node, observer and restricted profile. Direct navigation from SSH and the bell added no Fail2ban requests. |
| SSH.2 | Changing one node leaves others untouched. Connecting an agent never enables external delivery. | [HTTPS and two mTLS agents](../tests/agent_scenarios.py) with a synthetic executor. First setup, observer denial, disabling and independent statuses. Verified disabling alerts for an unavailable node from the panel. |
| SSH.3 | The owner distinguishes every sign-in from grouping by address. | Reproduced separate settings on official v0.18.1-rc.2 and development build. On a temporary HTTPS panel, sign-in from the same IP yielded one alert per participating node. Repeated root sign-ins grouped within 10 minutes. Selecting all sign-ins gave one extra notification each. Synthetic journal. |
| SSH.4 | Background refreshes, unrelated roles and removed servers receive no extra details. | [Access checks](../tests/control_scenarios.py) confirmed no settings in the summary, for a member or for a removed agent. The list omitted address history, recipients and write revisions. Opening the bell never reads the sign-in journal. |
| SSH.5 | Keyboard, mouse, touch, rotation and late responses preserve the right target. | At 320 pixels and after rotation, selected agent settings were saved while retaining the original panel server. A delayed response after close never reopened the form. Layout and permissions were rechecked after fixes. |

<a id="ssh--порты-openssh-и-fail2ban"></a>

## SSH · OpenSSH and Fail2ban ports

Baseline `8c9f2dd`. Checked active sockets, `sshd -T` configuration and the Fail2ban action’s TCP port. Checks preserve SSH settings and rule files. No tests blocked real network addresses. Lab sign-ins and services were confined to disposable VMs without network adapters.

| Item | Expected result | Check and outcome |
|---|---|---|
| SSH.6 | Show the sign-in port separately from the action port. | Ubuntu 24.04 confirmed actual port 2205 both with `ssh.service` and with `ssh.socket` alone. On Ubuntu 22.04 with OpenSSH 8.9, an inactive socket on 22 never replaced active port 2205. [Rust tests](../src/ssh_protection_fail2ban.rs) ignored an unrelated process and session forwarding port. |
| SSH.7 | Resolve service name `ssh/tcp` through the OS. Explain discrepancies and the next step. | Separate isolated Fail2ban. Ubuntu 24.04 with nftables on 22 and Ubuntu 22.04 with iptables-multiport from 0.11.2 on 22 detected the mismatch with 2205. With explicit port 2205 the standard nftables action matched the listener. The old action checks only the chain, so writes remain disabled after port detection. |
| SSH.8 | Unverified and ambiguous status blocks stricter rules and new bans. | [Installed panel](../tests/lab_ssh_fail2ban.py) with an isolated service lacking listener access, plus separate tests for substituted ports, multiple listeners and partial results. A supported action still allows lifting a ban on a verified address. Actual ban and unban changes to a test list used only an empty action. |
| SSH.9 | Explain the restriction before package installation, in the view and on mobile. | [Controlled Chromium responses](../tests/ssh_protection_browser.cjs) and visual review at 320 pixels. The conflict appeared above the settings. A configuration example appeared only for one verified port. An inaccessible ban list never showed a false zero. |

Review extended tests for incomplete socket lists and the old Ubuntu template. The first emulated run lacked some readings. Service checks used bounded OpenSSH and systemd timeouts. Only the disposable lab Fail2ban server lifetime increased. Individual Fail2ban command timeouts stayed unchanged. Retests passed 23 SSH protection tests, 17 agent scenarios, Clippy and Chromium. Installed service checks ran separately.

<a id="ssh--контрольный-вход-администратора"></a>

### SSH · Administrator verification sign-in

Baseline `e97b3e9`. Form availability, change authorization and verification of new sign-in were tested separately.

| Item | Expected result | Check and outcome |
|---|---|---|
| SSH.10 | An owner with `ssh-admin` on a supported node can fill out the form before connecting. | [Browser](../tests/ssh_admin_browser.cjs) and [executor checks](../src/ssh_config/tests.rs). Draft entry works without sign-in records. Applying or confirming requires a verified connection. |
| SSH.11 | A permanent root key can verify general settings. Closing one’s own access requires another administrator. | Rejected blocking root, exclusion from allowlists, group denial, MFA without an independent administrator, a restricted key and reuse of a previous connection. Adding a key source remains a separate operation. |
| SSH.12 | Verify version, effective state and retained access. | [Disposable VMs](../tests/lab_ssh_config.py) covered OpenSSH 8.9 and 9.6, an active root session and a second connection. General settings support in 8.9 leaves the OpenSSH 9.1 minimum for UTC-expiring temporary keys intact. |
| SSH.13 | Preserve working configuration if rollback preparation fails. | In Rust tests, service preparation failure and absence of an active timer each left the original file unchanged. One daemon-reload call replaced two. Unconfirmed changes can be rolled back from the panel. |
| SSH.14 | Group and user creation after verification sign-in cannot treat a partial check as approval. | Two cold `getent` calls took 5.02 and 5.56 seconds on the emulator. The original implementation limited each request to three seconds. Name and ID checks now share a 12-second limit. Session and password status checks run concurrently with a 10-second limit for Linux directory checks. A missing result blocks writes and identifies the check to repeat. |

Review identified duplicate recovery service reloads, incomplete explanations for blocked settings and a separate restriction on key expiry. General settings and temporary keys use distinct capability checks. OpenSSH 9.0 retained revocation without issuing new keys with UTC expiry. Version tests and the [OpenSSH change description](https://www.openssh.org/txt/release-9.1) confirmed the 9.1 boundary.

Initial runs found a setup timeout and stale plan rejection. Access checks remained mandatory. On repeat, Ubuntu 22.04 and 24.04 passed fresh real root sign-ins and explicit cancellation restoring original files. NSS failures and incomplete account states were reproduced and checked separately. Ubuntu 24.04 covered sign-in confirmation, rollback of another edit, group creation and name reuse with a new GID, user creation, key issuance, real sign-in, a bell event and revocation. These operations ran only in disposable VMs. Checked 70 SSH tests, 9 user management, 17 agent, 3 HTTPS scenarios, browser and Clippy.

<a id="ssh--пароль-и-ключ"></a>

### SSH · Passwords and keys

Baseline `75fccd0`. Selecting a sign-in method sends no password to Arivo. Initial and subsequent sign-ins use an external SSH client.

| Item | Expected result | Check and outcome |
|---|---|---|
| SSH.15 | With `AuthenticationMethods publickey`, enabling passwords requires explicit consent to a method change. | [Rust](../src/ssh_config/tests.rs) and [browser](../tests/ssh_admin_browser.cjs) rejected changes without consent. Preserved original file contents under the managed block, root password denial and protection of external method chains. |
| SSH.16 | Disabling keys must preserve administrator access. | Rejected disabling both methods, using a different account, missing active sudo password session, stale session, entering a code instead of a password, key-based confirmation and loss of sudo authority. Checked PID, connection address and fresh journal entry together. |
| SSH.17 | Use separate plans for enabling passwords, disabling keys, reenabling keys and disabling passwords. | [Real OpenSSH and HTTPS in isolated VMs](../tests/lab_ssh_config.py). Verified all four actions with a fresh sign-in after each. Original PAM and public key files remained intact. No test client secrets in responses or history. |
| SSH.18 | The interface identifies the required sign-in method for verification and explains restrictions. | Screens 320×680 and 680×320, method change confirmation, SSH command without session reuse or secrets, selection preserved on rotation, last method protected from disabling and older agent. Rust verified restoration of the original file on inability to confirm a new connection. |
| SSH.19 | After dispatch to an agent, a lost response requires reading state without another write. | [HTTPS and mTLS](../tests/ssh_identity_scenarios.py) with a lost executor response. Received `state=unknown`, then read the active trial settings. Sequence comprised plan, one application and a status request. A separate plan response was deliberately delayed 27 seconds. The browser sent apply and confirmation once each after both responses went missing. |
Review found inconsistent handling of lost responses and slow key reads. Delayed startup had caused simultaneous starts of an isolated service. One request now includes a separate startup allowance. The service lifetime remains eight seconds. In the Ubuntu 22.04 test the shell was sometimes unavailable immediately after key acceptance. Only the VM scenario increased client wait time. The production rollback timer stayed unchanged.

All four method changes completed on Ubuntu 22.04 with OpenSSH 8.9 and Ubuntu 24.04 with OpenSSH 9.6. On Ubuntu 24.04, both test panels were also stopped after allowing passwords where a key had been mandatory. After 180 seconds systemd restored the key requirement independently. SSH, PAM and key files matched the originals and a new root key sign-in succeeded. Rust passed 73 SSH checks and an agent response interruption scenario. Integration passed 4 HTTPS access tests, 17 agent, 65 maintenance and 38 permission checks. Clippy and Chromium were repeated. The coverage test copy used 65,770,288 of 67,108,864 bytes.

<a id="ssh--сменить-порт-при-сохранении-доступа"></a>

### SSH · Change ports while keeping access

Baseline `1535b62`. The [port change procedure](ssh.md#change-the-ssh-port) applies to both the panel host and selected agent. Verification sessions and files belonged only to disposable guests without network adapters.

| Item | Expected result | Check and outcome |
|---|---|---|
| SSH.20 | For one numeric `Port`, show the file and edit only its value. | [Rust](../src/ssh_config/tests.rs) checks the main file, standard `Include`, preservation of case, indentation, quoting, comments, newline and permissions. Implicit ports use the Arivo block. Verification rejects ambiguous sources, `ListenAddress`, exceeded read limits, busy ports and replaced files. |
| SSH.21 | Check access from the current network and a separate verification sign-in before applying. | [UFW tests](../tests/cases/ports.rs) with a local command substitute cover an inbound client address rule, different address and port, absent explicit permission, disabled UFW and contradictory status. Writes require explicit confirmation of network and console checks. Closing the verification session before timer setup triggers no restart. |
| SSH.22 | The owner sees the setting, consequences and recovery method for the selected server. | [Chromium](../tests/ssh_admin_browser.cjs) checks a changed source between opening and planning, explanation of disabled controls, both required acknowledgements, selection through rotation, new command port and lost response. In [HTTPS with an mTLS agent](../tests/ssh_identity_scenarios.py) only the test executor received confirmation and port. |
| SSH.23 | Keep the verification connection open during port change and require a new sign-in for confirmation. | [VMs](../tests/lab_ssh_ports.py) with OpenSSH 8.9 and 9.6. The original session stayed open. Journal and active connection confirmed root access on the new port. Ubuntu 22.04 changed the port file under `sshd_config.d` while preserving the main file. Ubuntu 24.04 covered the main file and standard `ssh.socket` generator. |
| SSH.24 | Failure or missing confirmation restores the original port. | The [model](../src/ssh_config/tests.rs) covers startup failure, generator, address and socket owner mismatch, stopped service and third-party edits while waiting. The [isolated VM timer](../tests/lab_ssh_ports.py) covers restoration without a running panel and fresh sign-in. |

On isolated Ubuntu 24.04 with `ssh.socket`, an independent timer restored the original file and port after both test panels stopped. Verified permissions, checksums and a new root connection to the previous port. UFW and Fail2ban service files stayed unchanged. Some early concurrent emulation runs could not confirm socket, recovery service or timer status. Application stopped before SSH changes. Only failed state reads are retried. After two failures the configuration stays intact and no second timer is created.

Review reproduced acceptance of a plan that would grow the file beyond 256 KiB. Size is now checked before writing, with regression cases for both port sources. System socket verification checks actual addresses and processes after restart because systemd data after `daemon-reload` could already show the new number while old listeners persisted. A late disconnect cannot count as confirmation.

Passed 20 SSH configuration tests, UFW check, 80 tests matching `ssh`, 4 SSH over HTTPS scenarios, 17 agent cases, 38 access separation checks, overall UI checks with controlled responses, Clippy and formatting. The sets partly overlap. The instrumented installation test copy used 65,935,392 of 67,108,864 bytes.

<a id="начальные-возможности-и-объяснения-189"></a>

## Initial capabilities and explanations [#189](https://github.com/Rabb1tof/arivo/issues/189)

Starting state `b3822fe`. Permissions and installer `d844e6e`. Monitoring and logs `8114410`. App launch and backups `137dcc3`. System action limits and rechecks follow below.

| Item | Expected result | Check and outcome |
|---|---|---|
| 189.1 | Each capability explains initial availability, confirmation and how to enable it. | The [administrator guide](server-permissions.md) describes all 35 local permissions. An [automated comparison](../tests/access-rules.test.mjs) matches UI keys against the executor and checks the minimal command for each action. |
| 189.2 | Enter and unattended installation select the same basic set. Explicit flags work independently of the default profile. | [Profile tests](../tests/cases/basic_permissions.rs) and installations with and without a terminal on separate VMs. The exact set was `app-deploy`, `app-logs`, `app-backups`, `connections` and `monitoring`. Checked manual exclusions and previous profiles. |
| 189.3 | The owner installs an app, sees status and logs, checks the version and locates backups. | The [installed panel](../tests/lab_basic_permissions.py) and [in-guest Chromium](../tests/lab_basic_browser.cjs) confirmed Docker launch, a marked log and history access. Checked restic status and storage path. Separately verified a missing component and manual-backup-only permission. |
| 189.4 | Load history is independent of managing an external service. | With real Docker, Chromium sent exactly one `service-config` with `monitor`, full container ID and phase. There were no management or restart fields. An additional check ruled out control commands and PID change. |
| 189.5 | Guidance identifies the current server, reason and next step. | [Services](../tests/basic_access.cjs), [launch and backups](../tests/basic_launch.cjs) and [system actions](../tests/basic_system.cjs) cover local denial, member roles, missing Docker and restic, old agent, monitoring mode, offline status and a busy maintenance window. After revocation, saving a network trial is blocked while rollback stays available. |
| 189.6 | Changing servers or rights recomputes guidance. API and MCP respect the same boundaries. | Checked explicit permissions refresh before metrics arrived, lost second response, assignment changes and late results. The [temporary panel test](../tests/automation_scenarios.py) checked approved HTTP and MCP requests and actual absence of control calls. |
| 189.7 | Updates and reinstall preserve choices. Agents and `observe` stay restricted. | A single permission was set on the baseline release. Upgrade and reinstall preserved the file. Fresh agent and `--profile observe` panel installations received no basic permissions. First launch in `observe` failed and inventory stayed empty. |
| 189.8 | Explanations work with keyboard, mouse and touch. Rotation preserves selection. | Chromium covered 320, 360, 390, 680, 1366 and 1440 CSS pixels. Verified Enter and space, hint focus, touch expansion, selection retention, document and dialog widths and absence of unrelated projects and administrator commands for members. |
| 189.9 | Update the installer, guides and comparison scenarios and reverify fixes. | [Installer help](../packaging/bootstrap.sh.in), [installation](installation.md), [test suite](../tests/README.md#initial-panel-permissions), fresh installation, migration and failure scenarios, and review results below. |

Initial `basic` checks used separate clean Ubuntu 24.04 VMs without network adapters. Pressing Enter during terminal installation and closing stdin for unattended installation gave the same five permissions. The [installed panel test](../tests/lab_basic_permissions.py) deployed a Docker app, checked state and version, logs, history, restic, denied app deletion and denied system journal access. An external container received history without management or restart. Full ID and PID stayed unchanged. Its log remained inaccessible. Revocation and switching to `observe` preserved history already enabled while blocking configuration changes.

A separate experiment prepared a local HTTP image with a test marker for the built-in IT-Tools recipe inside an isolated guest. It confirmed Compose startup, container ownership, history reads, log export, version check and backup status. The [standard CI scenario with a registry image](../tests/lab_catalog.py) also checks recipe updates. The test HTTP image cannot verify functionality of the third-party IT-Tools app.

A fresh agent installation had an empty permission list. An independent clean panel also tested explicit monitoring mode. On a panel with published `0.18.1-rc.2`, only `connections` remained enabled. Reinstalling with a development build and explicit `--profile all`, then reinstalling without flags preserved the `permissions.json` checksum.

Review fixed toggling two linked options in the interactive list. Both markers now recalculate against the list state the user saw. New shared stream readers are authorized before receiving retained messages. API and MCP denied adding management through approval despite history write access. Explicitly authorized auto-deploy requires no deletion grant. Public access remains a separate choice.

The first browser run inside the VM passed sign-in and log reads, but a shared assertion interrupted the check of available external container actions. The original log could not establish the exact cause. Assertions were split by operation. In the rerun, permissions arrived with metrics and all actions and refusals were confirmed. A separate browser fixture without permissions checks reading them on startup. A partial response from the second server never partially applies the first server’s permissions to the draft.

System checks revealed and fixed two issues. The panel’s own log was blocked without a system executor and an outdated snapshot could replace fresh executor availability. Browser tests separate initial verification without an executor from simulated server responses. Test capabilities apply only to that simulated section. Real installation jobs run separately.
