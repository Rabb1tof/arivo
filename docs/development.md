<a id="сборка-и-тесты"></a>

# Build and test

<!-- arivo-languages -->
**English** · [Русский](development.ru.md)
<!-- /arivo-languages -->

For translation and documentation checks, see [Add a language](add-language.md). The [test map](../tests/README.md) lists prerequisites for each environment.

The web process runs as `arivo`. A separate process handles privileged operations over a systemd Unix socket. The server lives in [src](../src), the interface and [reusable components](../web/components.js) in [web](../web), and the installer and packaging scripts in [packaging](../packaging).

<details>
<summary>Run locally for development</summary>

Building on Linux requires Rust, a C compiler and Python 3.10 or later. During the build, Python checks locale files and the approved package inputs offline. The installed panel does not need this check at runtime. Run these commands from the project directory.

```sh
cargo build --locked
export ARIVO_HOME="$(mktemp -d)"
target/debug/arivo setup-code
target/debug/arivo serve
```

Open `http://localhost:8731`. Reuse the same data directory when restarting. This mode disables the privileged executor.

</details>

<details>
<summary>Run checks without installing system services</summary>

You need Python 3, Node.js, npm and an OpenSSH client with ssh-keygen. The ACME test uses a local Pebble test certificate authority on Linux x86_64.

```sh
python3 -I -B tools/i18n.py check --generated
python3 -I -B tests/language_catalogs.py
python3 -I -B tests/language_docs.py
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
python3 tests/http_smoke.py target/debug/arivo
python3 tests/http_scenarios.py target/debug/arivo
python3 tests/agent_scenarios.py target/debug/arivo
bash tests/acme.sh
npm ci --ignore-scripts
npm test
npx --no-install playwright install --with-deps chromium --only-shell
npm run test:browser
```

For a local Rust coverage report, install the `llvm-tools-preview` component and run `bash tests/coverage.sh`.

</details>

[Test map and reports](../tests/README.md) · [Test and CI timing](testing-ci.md) · [GitHub Actions](https://github.com/Rabb1tof/arivo/actions) · [MIT license](../LICENSE)

<a id="обновление-снимков-для-документации"></a>

## Refresh documentation screenshots

The browser test build uses example addresses and destinations. You can capture the screens without contacting production servers.

```sh
export ARIVO_TEST_SCREENS="$(mktemp -d)"
node tests/docs_screens.cjs
```

Check labels, values and navigation in `overview.png` and `servers.png`. For access details, also use screenshots from `tests/ssh_admin_browser.cjs` in the browser suite. Check for private data before publishing.

[← All guides](README.md) · [Home](../README.md)
