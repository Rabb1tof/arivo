# Сборка и тесты

<!-- arivo-languages -->
[English](development.md) · **Русский**
<!-- source-sha256: 3bbea4d606cbaaae3988ead08412e47845647e1fe047265b0efa2282d8b3514a translation-sha256: b460dab7969086569890b8e6a09cb037ebe0235ce0302d6f8fe49147632ae943 -->
<!-- /arivo-languages -->

Для перевода и проверки документации см. [Как добавить язык](add-language.ru.md). В [карте тестов](../tests/README.ru.md) указаны требования каждого стенда.

Веб-процесс работает под пользователем `arivo`. Привилегированные операции выполняет отдельный процесс через Unix-сокет systemd. Исходники сервера находятся в [src](../src), интерфейс и [переиспользуемые компоненты](../web/components.js) — в [web](../web), установщик и упаковка — в [packaging](../packaging).

<details>
<summary>Локальный запуск для разработки</summary>

Для сборки на Linux нужны Rust, компилятор C и Python 3.10 или новее. При сборке Python проверяет языковые файлы и разрешённые для упаковки наборы без обращения к сети. Для работы установленной панели эта проверка не нужна. Выполните в каталоге проекта следующие команды.

```sh
cargo build --locked
export ARIVO_HOME="$(mktemp -d)"
target/debug/arivo setup-code
target/debug/arivo serve
```

Откройте `http://localhost:8731`. При перезапуске используйте тот же каталог данных. В этом режиме привилегированный исполнитель отключён.

</details>

<details>
<summary>Проверки без установки системных служб</summary>

Понадобятся Python 3, Node.js, npm и клиент OpenSSH с утилитой ssh-keygen. Проверка ACME использует локальный тестовый центр Pebble на Linux x86_64.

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

Для локального отчёта по Rust установите компонент `llvm-tools-preview` и выполните `bash tests/coverage.sh`.

</details>

[Карта сценариев и отчёты](../tests/README.ru.md) · [Время тестов и CI](testing-ci.ru.md) · [GitHub Actions](https://github.com/Rabb1tof/arivo/actions) · [Лицензия MIT](../LICENSE)

## Обновление снимков для документации

В тестовой сборке для браузера используются примеры адресов и назначений. Никакие запросы к рабочим серверам не нужны.

```sh
export ARIVO_TEST_SCREENS="$(mktemp -d)"
node tests/docs_screens.cjs
```

Сверьте подписи, значения и навигацию в файлах `overview.png` и `servers.png`. Для подробностей о доступе используйте также снимки из `tests/ssh_admin_browser.cjs` в составе браузерных проверок. Проверьте отсутствие приватных данных перед публикацией.

[← Все руководства](README.ru.md) · [На главную](../README.ru.md)
