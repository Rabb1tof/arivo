# Localization acceptance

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
