<a id="план-предрелизов-arivo"></a>

# Arivo prerelease roadmap

<!-- arivo-languages -->
**English** · [Русский](roadmap.ru.md)
<!-- /arivo-languages -->

Version links lead to GitHub milestones. Issue numbers lead to scenarios and acceptance criteria. Check open issues for milestone progress. A closed issue indicates that the change was verified and integrated into the shared branch. See [releases](https://github.com/Rabb1tof/arivo/releases) for installable builds.

All builds published in this cycle are prereleases. Milestones 0.15.0 and 0.16.0 merged through separate PRs without installable releases. Their capabilities are part of cumulative 0.17.0. [Installation and channel selection](release-channels.md).

## 0.20.0-rc.3 · SSH protection and Dashboard access

[Upgrade steps and rollback](release-channels.md#upgrade-to-0200-rc3)

- Check [SSH access](ssh.md) and correct a mismatched Fail2ban port. Review a new SSH port with an optional matching protection change and a timed rollback.
- Open [Traefik Dashboard](proxy.md#view-traefik-dashboard) on a separate page. Choose a [message time zone](operations.md#notification-delivery) per destination. Keep the display language across tabs and sign-ins.
- Refresh running services without repeating a full systemd and Docker scan for every short-lived unit.

## 0.20.0-rc.2 · SSH monitoring, page recovery and notifications

[Upgrade steps and rollback](release-channels.md#upgrade-to-0200-rc2)

- Check [SSH events](ssh.md) without repeatedly scanning the full list of historical service names. Recover interrupted page loads and preserve the selected server.
- Use [Quick actions](operations.md#panel-updates-and-keys) on Overview, choose the [display language](languages.md) in the sidebar and review [update messages](operations.md#notification-delivery) for each destination.

## 0.20.0-rc.1 · App updates and server routes

[Upgrade steps and rollback](release-channels.md#upgrade-to-0200-rc1)

- [#198](https://github.com/Rabb1tof/arivo/issues/198) — Select an [image tag](templates.md#image-tags) for one instance and confirm a change to the related images together.
- [#190](https://github.com/Rabb1tof/arivo/issues/190) — Manage [Traefik routes](proxy.md#traefik-routes-on-one-server), choose a website for 3x-ui and open Dashboard through the panel.

## 0.19.0-rc.1 · Operations, SSH and languages

[Upgrade steps and rollback](review-0.19-rc1.md) · [Checks for #182–187, SSH and #189](acceptance-182-187.md) · [Localization checks for #188](acceptance-188.md)

- **#182–184** — Find a container by port or ID, inspect Compose replicas and trace a failed request through logs and events.
- **#185–186** — Investigate CPU peaks, preview startup after reboot and check Git, deployment changes, backup verification and DNS.
- **#187** — Compare local sources with a running Compose project and [link it without redeploying](operations.md#link-external-compose).
- **SSH** — [Verify sign-in after changes](ssh.md), check Fail2ban ports and configure alerts per server.
- **#188–189** — Choose [account and notification languages](languages.md) independently. New panels start with [basic permissions](server-permissions.md). Upgrades retain local choices.

<a id="0181-rc2--исправления-после-повторного-ревью"></a>

## 0.18.1-rc.2 · Follow-up review fixes

[Upgrade steps](review-0.18.1-rc2.md) · [Panel and executor changes](https://github.com/Rabb1tof/arivo/pull/180)

Fixes cover system operation approvals, Traefik log rotation, recovery after reinstall, restic snapshot handling and app transfers. Scheduled checks and notification delivery changed. Finishing dpkg configuration now has a separate local permission.

<a id="0181-rc1--исправления-после-ревью"></a>

## 0.18.1-rc.1 · Review fixes

[Upgrade steps](review-0.18.1.md) · [Panel and executor changes](https://github.com/Rabb1tof/arivo/pull/178)

Verification covered restore, container updates, schedules and the request log. Fixes address [agent connectivity](https://github.com/Rabb1tof/arivo/issues/172), [recent sign-in selection](https://github.com/Rabb1tof/arivo/issues/173), [SSH notifications](https://github.com/Rabb1tof/arivo/issues/174) and [APT package updates](https://github.com/Rabb1tof/arivo/issues/176).

<a id="0180--серверы-доступ-и-ssh"></a>

## [0.18.0 · Servers, access and SSH](https://github.com/Rabb1tof/arivo/milestone/18)

### 0.18.0-rc.2

One cumulative prerelease addresses user reports, repeated operator permission checks and review findings V01–V38. [Upgrade changes and verification](review-0.18-rc2.md).

| Area | What to check | Issues |
| --- | --- | --- |
| Schedules and cleanup | Daily report in Moscow time, one-time checks, source selection, separate automatic deletion approval. Saving invalidates previous confirmation. | [#140](https://github.com/Rabb1tof/arivo/issues/140) · [#141](https://github.com/Rabb1tof/arivo/issues/141) · [#137](https://github.com/Rabb1tof/arivo/issues/137) · [#154](https://github.com/Rabb1tof/arivo/issues/154) · [#157](https://github.com/Rabb1tof/arivo/issues/157) · [#160](https://github.com/Rabb1tof/arivo/issues/160) |
| Logs and requests | Docker rotation, optional service messages, filters, request groups and User-Agent details. | [#148](https://github.com/Rabb1tof/arivo/issues/148) · [#152](https://github.com/Rabb1tof/arivo/issues/152) · [#139](https://github.com/Rabb1tof/arivo/issues/139) · [#151](https://github.com/Rabb1tof/arivo/issues/151) |
| SSH and Linux | Key issuance from the card, connection address, diagnostics, terminal, SSH and Fail2ban rules, recreation of a group with a new GID. | [#142](https://github.com/Rabb1tof/arivo/issues/142) · [#143](https://github.com/Rabb1tof/arivo/issues/143) · [#144](https://github.com/Rabb1tof/arivo/issues/144) · [#145](https://github.com/Rabb1tof/arivo/issues/145) · [#147](https://github.com/Rabb1tof/arivo/issues/147) · [#131](https://github.com/Rabb1tof/arivo/issues/131) |
| Sign-in events | History after a pause, simultaneous sign-ins, prompt delivery and opening the bell during polling. | [#146](https://github.com/Rabb1tof/arivo/issues/146) · [#130](https://github.com/Rabb1tof/arivo/issues/130) · [#168](https://github.com/Rabb1tof/arivo/issues/168) · [#167](https://github.com/Rabb1tof/arivo/issues/167) |
| Access and interface | Operator and owner permissions, API keys, sign-out, closing dialogs and buttons in port rows. | [#115](https://github.com/Rabb1tof/arivo/issues/115) · [#165](https://github.com/Rabb1tof/arivo/issues/165) · [#169](https://github.com/Rabb1tof/arivo/issues/169) · [#170](https://github.com/Rabb1tof/arivo/issues/170) · [#149](https://github.com/Rabb1tof/arivo/issues/149) · [#150](https://github.com/Rabb1tof/arivo/issues/150) |
| Backups | Last verified backup, app reconciliation, downtime and fresh address after startup. Recheck existing snapshots and finish restic cleanup. | [#120](https://github.com/Rabb1tof/arivo/issues/120) · [#121](https://github.com/Rabb1tof/arivo/issues/121) · [#127](https://github.com/Rabb1tof/arivo/issues/127) · [#132](https://github.com/Rabb1tof/arivo/issues/132) · [#155](https://github.com/Rabb1tof/arivo/issues/155) · [#158](https://github.com/Rabb1tof/arivo/issues/158) · [#166](https://github.com/Rabb1tof/arivo/issues/166) |
| Deployment | Pinned Git revision, image references, long Compose names, addresses and paths during recovery. | [#162](https://github.com/Rabb1tof/arivo/issues/162) · [#122](https://github.com/Rabb1tof/arivo/issues/122) · [#124](https://github.com/Rabb1tof/arivo/issues/124) · [#125](https://github.com/Rabb1tof/arivo/issues/125) · [#135](https://github.com/Rabb1tof/arivo/issues/135) · [#156](https://github.com/Rabb1tof/arivo/issues/156) |
| Transfer | Background app state and image, agent compatibility and data protection while copying. | [#123](https://github.com/Rabb1tof/arivo/issues/123) · [#136](https://github.com/Rabb1tof/arivo/issues/136) · [#159](https://github.com/Rabb1tof/arivo/issues/159) · [#164](https://github.com/Rabb1tof/arivo/issues/164) |
| Updates and approvals | Verify actual outcomes after disconnection, protect emergency bundles and finish updates after delayed startup. | [#126](https://github.com/Rabb1tof/arivo/issues/126) · [#133](https://github.com/Rabb1tof/arivo/issues/133) · [#153](https://github.com/Rabb1tof/arivo/issues/153) · [#161](https://github.com/Rabb1tof/arivo/issues/161) |
| Monitoring and alerts | Delivery order, missing samples, Telegram status, access revocation and duplicate prevention after write failure. | [#128](https://github.com/Rabb1tof/arivo/issues/128) · [#129](https://github.com/Rabb1tof/arivo/issues/129) · [#134](https://github.com/Rabb1tof/arivo/issues/134) · [#138](https://github.com/Rabb1tof/arivo/issues/138) · [#163](https://github.com/Rabb1tof/arivo/issues/163) |

### 0.18.0-rc.1

The first build included server management, SSH and updated guides. You can install rc.2 directly.

| Stage | Result | Issues |
| --- | --- | --- |
| 1. Servers | Server selection at the top of the menu, dedicated list and quick actions. A single server’s metrics appear once. | [#73](https://github.com/Rabb1tof/arivo/issues/73) · [#74](https://github.com/Rabb1tof/arivo/issues/74) |
| 2. Access | Create Linux users and primary groups. Separate Arivo team permissions from app client access. | [#75](https://github.com/Rabb1tof/arivo/issues/75) · [#76](https://github.com/Rabb1tof/arivo/issues/76) |
| 3. Clear actions | Updates from About, Git connections, notifications, wide-screen overview and consequences of disabling agents and other important actions. | [#97](https://github.com/Rabb1tof/arivo/issues/97) · [#77](https://github.com/Rabb1tof/arivo/issues/77) · [#78](https://github.com/Rabb1tof/arivo/issues/78) · [#88](https://github.com/Rabb1tof/arivo/issues/88) |
| 4. SSH preparation | Separate administrator permission, rule verification, backup access and local rollback without panel connectivity. | [#85](https://github.com/Rabb1tof/arivo/issues/85) · [#81](https://github.com/Rabb1tof/arivo/issues/81) |
| 5. Grant access | Account selection, key generation and upload, expiry and address restrictions, Linux passwords and sign-in rules. | [#79](https://github.com/Rabb1tof/arivo/issues/79) · [#80](https://github.com/Rabb1tof/arivo/issues/80) · [#82](https://github.com/Rabb1tof/arivo/issues/82) |
| 6. Administration | User and group restrictions, root protection, SSH port and verified session management. | [#83](https://github.com/Rabb1tof/arivo/issues/83) · [#84](https://github.com/Rabb1tof/arivo/issues/84) |
| 7. Assignments | Public keys in profiles, recipient invitations and revocation across multiple servers. | [#89](https://github.com/Rabb1tof/arivo/issues/89) · [#90](https://github.com/Rabb1tof/arivo/issues/90) · [#93](https://github.com/Rabb1tof/arivo/issues/93) |
| 8. Diagnostics | Sign-in notifications and denial analysis by account, address and port. | [#91](https://github.com/Rabb1tof/arivo/issues/91) · [#92](https://github.com/Rabb1tof/arivo/issues/92) |
| 9. Additional protection | SSH second factor, Fail2ban and secure terminal with separate permissions. | [#94](https://github.com/Rabb1tof/arivo/issues/94) · [#95](https://github.com/Rabb1tof/arivo/issues/95) · [#96](https://github.com/Rabb1tof/arivo/issues/96) |
| 10. Follow-up review | Regression scenarios below, followed by independent verification of the panel and fixes. | [#117](https://github.com/Rabb1tof/arivo/issues/117) |
| 11. Release | Documentation navigation, upgrade and desktop and phone scenarios, one signed prerelease. | [#86](https://github.com/Rabb1tof/arivo/issues/86) · [#87](https://github.com/Rabb1tof/arivo/issues/87) |

<a id="что-проверяем-после-0170-rc1"></a>

### Checks after 0.17.0-rc.1

[Upgrade preparation and 0.18.0 scenarios](review-0.18.md)

| Area | Scenarios | Issues |
| --- | --- | --- |
| Projects and publishing | Stale tab, first launch, Git Compose image, route recovery | [#98](https://github.com/Rabb1tof/arivo/issues/98) · [#101](https://github.com/Rabb1tof/arivo/issues/101) · [#102](https://github.com/Rabb1tof/arivo/issues/102) · [#105](https://github.com/Rabb1tof/arivo/issues/105) |
| Backups | Restore completeness, destination and downtime, large index, readiness criteria | [#99](https://github.com/Rabb1tof/arivo/issues/99) · [#100](https://github.com/Rabb1tof/arivo/issues/100) · [#111](https://github.com/Rabb1tof/arivo/issues/111) · [#113](https://github.com/Rabb1tof/arivo/issues/113) |
| Transfers | Verify publication before source shutdown, protect data during cleanup | [#104](https://github.com/Rabb1tof/arivo/issues/104) · [#106](https://github.com/Rabb1tof/arivo/issues/106) |
| Maintenance | Complete a queue step, rollback version, skip one image update | [#103](https://github.com/Rabb1tof/arivo/issues/103) · [#107](https://github.com/Rabb1tof/arivo/issues/107) · [#108](https://github.com/Rabb1tof/arivo/issues/108) |
| Monitoring | Partial Docker data, consistent statuses, checks on revoked nodes | [#109](https://github.com/Rabb1tof/arivo/issues/109) · [#110](https://github.com/Rabb1tof/arivo/issues/110) · [#112](https://github.com/Rabb1tof/arivo/issues/112) |
| Clients | Closing a form during issuance, local server restrictions | [#114](https://github.com/Rabb1tof/arivo/issues/114) · [#115](https://github.com/Rabb1tof/arivo/issues/115) |

<a id="до-стабильного-выпуска"></a>

### Before stable release

The decision on which Caddy builds to ship awaits separate review in [#116](https://github.com/Rabb1tof/arivo/issues/116). Prerelease approval excludes stable publication.

<a id="предыдущие-этапы"></a>

## Previous milestones

## [0.11.0](https://github.com/Rabb1tof/arivo/milestone/8)

Choose signed prereleases under **Maintenance → Updates**. System packages show check progress and results. Security distinguishes stopped instances from errors. Other changes cover the bell, request log, GitHub connection and single-repository keys.

[#51](https://github.com/Rabb1tof/arivo/issues/51) · [#52](https://github.com/Rabb1tof/arivo/issues/52) · [#53](https://github.com/Rabb1tof/arivo/issues/53) · [#54](https://github.com/Rabb1tof/arivo/issues/54) · [#55](https://github.com/Rabb1tof/arivo/issues/55) · [#56](https://github.com/Rabb1tof/arivo/issues/56) · [#57](https://github.com/Rabb1tof/arivo/issues/57)

## [0.11.1](https://github.com/Rabb1tof/arivo/milestone/15)

The wizard checks Git and Docker tools. The disk section supports smartmontools installation. Instance cards support dependency updates from a prepared commit or image.

[#58](https://github.com/Rabb1tof/arivo/issues/58) · [#59](https://github.com/Rabb1tof/arivo/issues/59)

## [0.11.2](https://github.com/Rabb1tof/arivo/milestone/16)

Under **Dependencies**, prepare changes in a new Git branch. Creating that branch and deploying a reviewed commit require separate decisions.

[#60](https://github.com/Rabb1tof/arivo/issues/60)

## [0.12.0](https://github.com/Rabb1tof/arivo/milestone/9)

Infrastructure now maps services and connections. Server cards support temporary SSH access.

[#33](https://github.com/Rabb1tof/arivo/issues/33) · [#34](https://github.com/Rabb1tof/arivo/issues/34)

## [0.12.1](https://github.com/Rabb1tof/arivo/milestone/17)

Manage Arivo members and groups under **Settings**. Manage Linux users and groups separately on server cards.

[#61](https://github.com/Rabb1tof/arivo/issues/61) · [#62](https://github.com/Rabb1tof/arivo/issues/62)

## [0.13.0](https://github.com/Rabb1tof/arivo/milestone/10)

Compare a node to a profile, inspect differences and configure event rules and maintenance plans.

[#36](https://github.com/Rabb1tof/arivo/issues/36) · [#37](https://github.com/Rabb1tof/arivo/issues/37) · [#38](https://github.com/Rabb1tof/arivo/issues/38)

## [0.14.0](https://github.com/Rabb1tof/arivo/milestone/11)

Moving an instance to another server includes data and startup checks and the option to return to the original instance.

[#35](https://github.com/Rabb1tof/arivo/issues/35)

## [0.15.0](https://github.com/Rabb1tof/arivo/milestone/12)

Save personal templates from instances. The wizard adds launch profiles for apps and bots without public ports.

[#39](https://github.com/Rabb1tof/arivo/issues/39) · [#40](https://github.com/Rabb1tof/arivo/issues/40)

## [0.16.0](https://github.com/Rabb1tof/arivo/milestone/13)

The catalog includes Headscale and AdGuard Home. Setup checks HTTPS, port availability and DNS access boundaries.

[#41](https://github.com/Rabb1tof/arivo/issues/41) · [#42](https://github.com/Rabb1tof/arivo/issues/42)

## [0.17.0](https://github.com/Rabb1tof/arivo/milestone/14)

VPN and proxy cards support client access management, initially for Outline keys and Headscale nodes and invitations.

This stage also includes [per-server permissions and the tool bundle](server-permissions.md), review of launch changes and API and MCP key expiry. Two review passes cover upgrades retaining access, stopping services, backups and schedules, reconciling after disconnection and performance measurements. [Prerelease checks](review-0.17.md).

[#43](https://github.com/Rabb1tof/arivo/issues/43)

<a id="как-читать-приоритеты"></a>

## Understand priorities

- **P0** — Core tasks for upcoming releases and issues blocking work.
- **P1** — Next major capabilities and shared mechanisms.
- **P2** — Expanded server management, diagnostics and security.
- **P3** — Features depending on several connected components.
- **P4** — Additional workflows for specific tasks.

Milestones and dependencies determine the exact order. For example, managing Linux users requires restricted server access, so temporary SSH access comes first.
