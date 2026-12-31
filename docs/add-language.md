# Add a language

<!-- arivo-languages -->
**English** · [Русский](add-language.ru.md)
<!-- /arivo-languages -->

[Contribution guide](../CONTRIBUTING.md) · [Terminology](localization-inventory.md#terminology) · [Try the product](languages.md) · [Tests](../tests/README.md#languages-and-compatibility)

Use Polish (`pl`, **Polski**) below as an example. You can contribute just the documentation, Telegram, the panel or another surface. English is the source. Keep each translated sentence in its locale. Use English for your branch, commit and PR.

From the repository root, use Python 3.10 or later and Node.js with Intl. The [tool](../tools/i18n.py) discovers local manifests. No online translator, provider credentials or running server are needed for validation. Keep logs, secrets and user content private.

## 1. Start a draft

```sh
python3 tools/i18n.py add pl --name "Polski" --surfaces docs,telegram
python3 tools/i18n.py check pl
```

To begin with documentation alone, use `--surfaces docs`. You can run `add` again later with the other surfaces. It fills missing inputs, keeps existing translations, review state and documentation and starts new surfaces as `draft`. New languages use a canonical tag, a native name and `ltr` by default. For a right-to-left script, pass `--direction rtl` when creating the locale.

Open `i18n/locales/pl/locale.json`. Its `surfaces` object controls readiness independently for `docs`, `panel`, `cli`, `telegram`, `discord`, `mail`, `webhook` and `notes`. Tags, aliases and optional parent references must be unique and unambiguous. A parent must exist, support the ready surface and form no cycle. The [surface definitions](../i18n/surfaces.json) select the shared groups. A language contribution requires no client registration or policy edit.

## 2. Translate an article

Replace the draft comment and title in `docs/README.pl.md` with a Polish introduction and useful navigation. For example, use the heading **Arivo — dokumentacja** and the introduction “Wybierz temat. Przy brakującym tłumaczeniu znajdziesz oznaczenie English.” A documentation-only language needs no runtime dictionaries.

For each additional article, start from the English file in this revision. Save `docs/installation.md` as `docs/installation.pl.md` or `README.md` as `README.pl.md` in the same directory. Keep a single top-level title, the heading levels and order, warnings, tables, example commands, image paths and links. Translate alt text and visible labels. Remove the copied language block from a new file. Use relative links to the matching translated topics and headings. For an untranslated target, link to that exact English path and include **English** in the link label. Keep existing shared fragments working with a literal anchor such as `<a id="previous-heading"></a>` before a renamed heading.

Use inline Markdown links and images, ATX headings beginning with `#`, and fenced code examples. The [documentation checker](../tools/i18n_docs.py) compares local paths, fragments, headings, assets, external URL targets and installation commands offline. The project requires complete English and Russian guides. Additional locales can translate a subset. Generated language links stay on the same page and revision. The index of a partial locale includes the root README and shows **(English)** beside untranslated topics. German readers use the [English documentation](README.md) where no German article exists.

Each translated page records SHA-256 revisions for its English source and the translation. A changed input requires a fresh review. The language switch between `arivo-languages` comments is generated and excluded from both revisions. Keep your own text outside that block. After reviewing all changed articles for a language, record it.

```sh
python3 tools/i18n.py record pl --surfaces docs
```

Set only `"docs": "ready"` in the Polish manifest, run the build in step 5 and inspect the same topic in both directions. Polish appears on available pages, never in the app or bot because of documentation alone. For a change to an English guide and its mandatory Russian counterpart, run `python3 tools/i18n.py record ru --surfaces docs` after review and rebuild.

## 3. Translate messages

For a Telegram draft, compare each generated group with the English messages and translator context in `i18n/locales/pl/source.json`. Edit the corresponding group files in that folder. A `null` value means missing. Leave message IDs and JSON structure in place. Use plain text, complete sentences and the exact names inside braces in every variant. No markup, executable expressions or additional parameters. Preserve identifiers, paths, flags, ports, placeholders, commands and literal examples. For example, `telegram.menu` can become “Menu główne”.

[Contracts](../i18n/contracts.json) define argument types. `text` carries exact values such as names and ports, `integer` whole counts, `number` numeric quantities including fractions and `message` an approved nested server explanation. A plural contract names its selector. Provide every cardinal category for the target language, including `other`. For example, the Polish value of `updates.available.count` in `shared.json` can be previewed as follows.

```json
{
  "one": "Dostępna jest {count} aktualizacja",
  "few": "Dostępne są {count} aktualizacje",
  "many": "Dostępnych jest {count} aktualizacji",
  "other": "Dostępne aktualizacje: {count}"
}
```

Save the translated value and run this local preview from the repository root. Compare the output with [shared formatting samples](../tests/language_samples.json). The formatter rounds display quantities to at most three decimal places. Check the categories again after an Intl or ICU update.

```sh
node --input-type=commonjs -e '
const tag = "pl";
const forms = require("./i18n/locales/" + tag + "/shared.json")["updates.available.count"];
const number = new Intl.NumberFormat(tag, { maximumFractionDigits: 3 });
const rule = new Intl.PluralRules(tag, { maximumFractionDigits: 3 });
for (const n of require("./tests/language_samples.json").counts) {
  console.log(n, forms[rule.select(n)].replace("{count}", number.format(n)));
}'
```

Once all Telegram groups have been reviewed, run the first command below. Before building, set `"telegram": "ready"`. Other services keep their existing choices. Repeat for the panel when desired. Keep `panel` in draft until it is complete.

```sh
python3 tools/i18n.py record pl --surfaces telegram
python3 tools/i18n.py build
python3 tools/i18n.py add pl --surfaces panel
python3 tools/i18n.py check pl
```

If a check names a stale group, compare the affected English source, contract and translation. Rerun `add` to refresh source context and fill new keys. Review any group shared with an already ready surface before recording again. The tool records reviewed message revisions in `review.json`. Draft coverage alone never enables a selector.

## 4. Add release notes independently

Use `python3 tools/i18n.py add pl --surfaces notes`. Keep the generated language marker in `CHANGELOG.pl.md`. For a Polish pilot, copy the exact version heading and all entries for one version from the [English history](../CHANGELOG.md). Translate the entries, retaining order, numbers, commands, compatibility warnings and recovery steps. Keep each entry on one line, up to 360 characters, with at most 24 changes per release and 128 KiB per file. English, Russian and German require the complete matching history.

After review, use `python3 tools/i18n.py record pl --surfaces notes` and set `"notes": "ready"`. Verify that only the translated version changes. Other versions keep verified English notes for that same version with an explicit label. Leave signing and publication to the authorized release workflow.

## 5. Check and submit

```sh
python3 tools/i18n.py check
python3 tools/i18n.py build
python3 tools/i18n.py check --generated
python3 -I -B tests/language_docs.py
python3 -I -B tests/language_catalogs.py
node --test tests/language.test.mjs
```

### Run the fourth-language test

Start with the unmodified English, Russian and German build on Linux. Use the same revision for the source and the panel binary. The [test](../tests/fourth_language.py) needs the project’s Rust dependencies cached locally, Node.js, Playwright and its Chromium browser.

```sh
ARIVO_TEST_BINARY=target/debug/arivo python3 -I -B tests/fourth_language.py
```

The test adds Polish inside a temporary copy. It checks documentation links, retries a Telegram delivery against a local receiver, rejects incomplete panel messages and builds a panel with one translated release. It signs in with temporary accounts, then tests a downgrade and restoration against a copy of the database. Only the example phrases are translated. Keep the synthetic catalog out of the product.

Cargo uses a temporary target directory by default. To reuse compiled dependencies in CI, set `ARIVO_FOURTH_LANGUAGE_TARGET` to a disposable directory reserved for this job. Keep the original binary outside it.

### Review the translation

- Ask a fluent reviewer to test singulars, plurals, fractions, long names and accents, especially warnings about deletion, access loss, downtime, consent and recovery. Confirm which server, action and data are involved.
- Check keyboard focus, touch, 320-pixel width, 200% zoom and direction. Review chart captions and previews using synthetic examples. Browser dialogs, OS controls and original terminal output may have their own language.
- Check that rerunning generation leaves the same files. Inspect the changed locale files, translated pages, generated switches and registry. A docs-only change must leave runtime packages unchanged. The English agent instructions and PR template, upstream xterm notes and independently validated release histories are outside the guide pairs.
- Follow the [build guide](development.md) for a local panel and broader tests. Include the tested revision, reviewed surfaces, representative examples and unverified cases in your English PR. Identify native-language review separately from automated checks.
