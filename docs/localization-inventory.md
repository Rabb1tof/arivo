# Language inventory and terminology

<!-- arivo-languages -->
**English** · [Русский](localization-inventory.ru.md)
<!-- /arivo-languages -->

This is a review map for [issue #188](https://github.com/Rabb1tof/arivo/issues/188). See the [acceptance report](acceptance-188.md) for results. Use the source inventory to find renderers, invariants and decisions. Review the rendered result as well. A literal can be a fragment of a sentence, a shared label or a test value.

## Reproduce the inventory

Use a clean checkout and a task-owned environment. The pinned scanner dependencies target CPython 3.12 on x86_64 Linux. The Python bindings and both grammars use the MIT license. They are review tools and add no dependency to the panel, installer or agent.

```sh
work=$(mktemp -d)
python3.12 -m venv "$work/venv"
"$work/venv/bin/python" -m pip install --only-binary=:all: --require-hashes -r tools/inventory-requirements.txt
"$work/venv/bin/python" -B tests/language_inventory.py
"$work/venv/bin/python" -B tools/i18n_inventory.py > "$work/inventory.jsonl"
```

Record the source revision with the result. For a source-only copy, pass `--files-from` with the relative file list from `git ls-files` for that snapshot. Include newly added files in the review. Compare by owner and fingerprint to find new candidates even when source lines move. Preserve the report and remove the temporary environment following the [cleanup guide](safe-operations.md#cleanup).

Each JSON line identifies the surface, file, one-based line and byte column, owning module, relevant test entry point, classification, reason, placeholders and source fingerprint. The `source.` keys identify source candidates within a revision. The catalog defines stable runtime keys. Never derive an action, approval or persisted identity from a fingerprint. Stream records identify a file boundary and contain no captured values.

| Disposition | Treatment |
|---|---|
| `product-copy` | Review in context. Localize rendered messages, preserve literal examples and route contributor text to the appropriate guide or form. |
| `protocol-or-identifier` | Preserve commands, URLs, machine fields, tool IDs, code, tags, ports, schema values and verified bytes. Inspect any use of localized words as a decision or field name. |
| `user-data` | Keep the user's original names, paths, draft, history and delivery content. Validate permission and render as plain text. |
| `third-party-output` | Preserve redacted original output. Explain failures and recovery separately. Use the supported accessibility settings of bundled libraries. |
| `test-fixture` | Keep deliberate language fixtures. Verify the default independently of the fixture language. |
| `documented-exception` | Inspect static images visually. Keep cryptographic material, licenses and dependency lock data unchanged during copy edits. Review files without text at their generator. |

The scanner parses Rust and JavaScript syntax, Python string nodes and the remaining text inputs by line. It includes English display calls, HTML fragments, generated CSS content, CLI help and embedded SQL. It flags candidates conservatively. Source counts include repeated entries, code examples and fragments. Inspect dynamic composition, formatting, native browser UI and generated files separately.

## Starting revision

The [reviewed source snapshot](https://github.com/Rabb1tof/arivo/tree/f7b6c8de53f843f35962713ee075a52e8761f5ec) covers the operations series, SSH work, initial permissions, project guidance, forms and automation. Two successive runs over its 669 tracked files produced identical JSON lines. The snapshot contains 18,263 candidate occurrences, 47,064 protocol or identifier records, 70,604 fixture records, 21 documented exceptions and 11 explicit user or external data boundaries. A reviewed candidate can yield zero or several catalog messages.

The scan flagged 238 locations in 37 files for a closer look. Among them are 111 comparisons or patterns, 121 possible field names, three CSS selectors and three SQL statements. Some are compatibility reads, others are presentation or control decisions. Check the producer and consumer together.

| Path through the product | Boundary to verify | Evidence to collect |
|---|---|---|
| Setup, accounts, browser and broker | Anonymous selection, owner, durable member ID, separate sessions, permissions and unsaved state | [Browser scenarios](../tests/controls.cjs), [HTTP](../tests/http_scenarios.py) and [agent](../tests/agent_scenarios.py) |
| Bell, audit, access decisions and operations | Destination, result, class, timestamp, pending review identity and old free text | [Store](../src/store.rs), [trace](../src/trace.rs), [notification routes](../web/delegation.js) and [control tests](../tests/control_scenarios.py) |
| Deployment, projects, backups and maintenance | Field IDs, conflict and error codes, fixed schedules, no repeated mutation | [Deployment review](../src/deploy_review.rs), [backup flow](../web/backups.js) and [installed tests](../tests/README.md) |
| Catalog, templates and dependency UI | Translate descriptions independently of recipe values, signatures, Git refs and image digests | [Catalog tests](../tests/check_catalog.sh) and [Git scenarios](../tests/lab_git.py) |
| Telegram, Discord, email and webhooks | Render per destination, freeze queued payloads, preserve interaction IDs and label original deliveries | [Queue](../src/notify.rs), [Telegram](../src/telegram.rs), [charts](../src/chart.rs) and [insights scenarios](../tests/insights_scenarios.py) |
| Installer, CLI, services, agents and containers | Prompts, help, early failures, script output, package progress and service identifiers | [Installer tests](../tests/ci_install.sh) and [bootstrap](../packaging/bootstrap.sh.in) |
| Generated output and distribution | Browser MIME, cache, CSP, offline use, export contents, signed notes, scripts, checksums and embedded assets | [Asset builder](../build.rs), [predecessor](../tests/build_baseline.sh), [packaging](../packaging/package.sh) and [update tests](../tests/cases/update.rs) |
| Contribution and publishing | Bilingual navigation, form selection, commit and PR text, workflow summaries, release instructions and public assets | [Contribution rules](../CONTRIBUTING.md) and [workflow tests](../tests/test_ci_workflows.py) |

For each row check successful, denied, empty, offline, failed and interrupted states where they exist. Record simulated and live evidence independently. Inspect translated text with a long target name, expansion and reduced viewport width. Revisit this map when a new UI, event producer or channel is added.

## Terminology

| Meaning | English | Русский | Deutsch |
|---|---|---|---|
| Account preference | Display language | Язык интерфейса | Anzeigesprache |
| Destination preference | Message language | Язык сообщений | Nachrichtensprache |
| Authenticated access | Sign in | Войти | Anmelden |
| Session end | Sign out | Выйти | Abmelden |
| Server agent | Agent | Агент | Agent |
| Application | App | Приложение | App |
| Deployment unit | Instance | Инстанс | Instanz |
| Install a workload | Deploy | Развернуть | Bereitstellen |
| Read current state again | Refresh | Обновить данные | Neu laden |
| Install a new version | Update | Обновить версию | Aktualisieren |
| Newly available version | Update available | Доступно обновление | Update verfügbar |
| Backup | Backup | Резервная копия | Sicherung |
| Restore data | Restore | Восстановить | Wiederherstellen |
| Log of events | Event log | Журнал событий | Ereignisprotokoll |
| Management rights | Permissions | Разрешения | Berechtigungen |
| Password authentication | Password sign-in | Вход по паролю | Anmeldung mit Passwort |
| Public key authentication | Sign in with an SSH key | Вход по SSH-ключу | Anmeldung mit SSH-Schlüssel |
| Recover previous state | Roll back | Откатить изменения | Änderungen zurücknehmen |
| Untouched historical content | Original text | Исходный текст | Originaltext |

Keep proper names such as Arivo, Docker, Fail2ban, Caddy and Traefik. Preserve case in commands and identifiers. Distinguish a read from a write even when the source uses one word for both. Name the affected object and describe the consequence in warnings. Follow the [interface examples](ux-writing.md).


## Offline formatting and build inputs

[Build the registry](../tools/i18n.py) with Node.js Intl and Python 3.10 or later. Each surface declares its [message groups](../i18n/surfaces.json). [Contracts](../i18n/contracts.json) declare named parameters, types and the number that selects a plural variant. Use text parameters for identifiers, IP addresses, ports, checksums and other verbatim values. Use numbers for human-readable quantities. The formatter rounds display quantities to at most three decimal places before choosing a variant. It leaves values inside the arguments untouched.

The Rust build runs the validator with Python's isolated mode and the checked-in [registry](../i18n/registry.json). It needs no network, Node.js or external locale service for this step. It embeds only the listed runtime JSON and [Unicode license](../i18n/UNICODE-LICENSE.txt). Catalog URLs contain the registry revision so an old tab cannot read a different build's messages from the same path. Regenerate with `python3 tools/i18n.py build` after a reviewed translation change.

The [Rust runtime](../src/language.rs) uses ICU4X 2.4.0 with compiled plural and decimal data and `fixed_decimal` 0.7.3. The locale core was already present. The lockfile adds `icu_decimal`, `icu_plurals`, `icu_locale_fallback`, their three data packages and `fixed_decimal`. These use Unicode-3.0. No new browser library is required. [ICU4X plural rules](https://docs.rs/icu_plurals/latest/icu_plurals/struct.PluralRules.html) and [Intl.PluralRules](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Intl/PluralRules) must agree on [the shared examples](../tests/language_samples.json). Recheck the examples and supported categories when updating either runtime.

The server loads a message group on first use and retains one immutable copy per registered language and group. Number formatters are cached per thread using registered tags only. Pass the language explicitly. Missing translations retry the English key. An absent English message or invalid arguments produce a generic message and a diagnostic code, without logging parameter values.
