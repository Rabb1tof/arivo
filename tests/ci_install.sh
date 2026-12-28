#!/usr/bin/env bash
# The full installation changes systemd. Run it only on a fresh hosted CI VM.
set -euo pipefail
if [[ "$(hostname)" == arivo-lab-* && "${ARIVO_LAB_VM:-}" == yes ]]; then
    export RUNNER_TEMP=/tmp
else
    [[ "${GITHUB_ACTIONS:-}" == true && "${RUNNER_ENVIRONMENT:-}" == github-hosted ]]
fi
[[ ! -e /etc/arivo && ! -e /var/lib/arivo && $(id -u) != 0 ]]
binary=$(realpath "$1")
umask 077
installer=(sudo)
if [[ -n "${ARIVO_CLI_PROFILE:-}" ]]; then
    installer+=(env "LLVM_PROFILE_FILE=$ARIVO_CLI_PROFILE")
fi
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"; rm -f -- "$RUNNER_TEMP/.owner-fixture"' EXIT
openssl genpkey -algorithm ED25519 -out "$scratch/test.pem"
channel="$scratch/channel"
sh packaging/package.sh "$binary" "$scratch/test.pem" "$channel" "file://$channel"
(
  cd "$channel"
  sh -n install.sh
  sha256sum -c SHA256SUMS
  cp arivo-linux-x86_64.gz saved
  printf broken > arivo-linux-x86_64.gz
  if sudo sh install.sh panel --local --profile all > "$scratch/invalid" 2>&1; then
    echo 'Corrupted download accepted'
    exit 1
  fi
  test ! -f /usr/local/bin/arivo
  mv saved arivo-linux-x86_64.gz
)
python3 -u tests/lab_bootstrap.py "$binary" "$scratch/test.pem"
python3 -u tests/lab_lan.py
"${installer[@]}" sh "$channel/install.sh" panel --local --profile all > "$scratch/setup"
cmp "$binary" /usr/local/bin/arivo
test "$(systemctl show arivo -p User --value)" = arivo
curl -fsS http://127.0.0.1:8731/healthz
"${installer[@]}" arivo update check
sudo systemctl start docker
sudo docker compose version
if [[ "${ARIVO_LAB_VM:-}" != yes ]]; then
(
  cd "$scratch"
  if ! apt-get download busybox-static; then
    sudo apt-get -o Acquire::Languages=none -o Acquire::Retries=2 update -qq
    apt-get download busybox-static
  fi
  dpkg-deb -x busybox-static*.deb busy
  mkdir -p image/bin image/tmp
  cp "$(find busy -type f -name busybox -print -quit)" image/bin/busybox
  ln -s busybox image/bin/sh
  # The runner uses umask 077. Keep credentials private but make the
  # fixture executable without CAP_DAC_OVERRIDE inside the container.
  chmod 0755 image image/bin image/bin/busybox
  chmod 1777 image/tmp
  tar --owner=0 --group=0 -C image -cf - . | sudo docker import - arivo-test:local
)
fi
sudo docker run --rm --network none --read-only --cap-drop ALL \
    --security-opt no-new-privileges:true arivo-test:local /bin/busybox echo 'ok  fixture_runs_without_capabilities'
# Keep existing services on the hosted runner untouched. Simulate a gateway
# forwarding public 80/443 to isolated local ports, then test both a busy and
# a free socket with real TLS. The application still receives the normal Host.
export TEST_HTTPS=19443
sudo install -d /run/systemd/system/arivo-broker@.service.d
printf '%s\n' '[Service]' 'Environment=ARIVO_PROXY_HTTP_PORT=19080 ARIVO_PROXY_HTTPS_PORT=19443' |
  sudo tee /run/systemd/system/arivo-broker@.service.d/listeners.conf >/dev/null
sudo systemctl daemon-reload
python3 -u tests/lab_services.py
if [[ "${ARIVO_LAB_VM:-}" == yes && "$(hostname)" == arivo-lab-* ]]; then
    python3 -u tests/lab_ssh_config.py
fi
python3 -u tests/lab_ports.py
python3 -u tests/lab_monitoring.py
python3 -u tests/lab_stream.py
python3 -u tests/lab_deploy.py
if [[ "${RUNNER_ENVIRONMENT:-}" == github-hosted ]]; then
    python3 -u tests/lab_catalog.py
    python3 -u tests/lab_clients.py
    python3 -u tests/lab_maintenance.py
    python3 -u tests/lab_systemd.py
    python3 -u tests/lab_os_access.py
    python3 -u tests/lab_ssh_keys.py
    python3 -u tests/lab_ssh_terminal.py
    python3 -u tests/lab_linux_accounts.py
    python3 -u tests/lab_migration.py
fi
if [[ "${RUNNER_ENVIRONMENT:-}" == github-hosted && "${ARIVO_CONTAINER_TEST:-}" == yes ]]; then
    python3 -u tests/lab_backup.py
fi
python3 -u tests/lab_control.py
python3 -u tests/lab_domains.py
if [[ "${RUNNER_ENVIRONMENT:-}" == github-hosted ]]; then
    python3 -u tests/lab_network_templates.py
fi
python3 -u tests/lab_remove_instance.py
python3 -u tests/lab_access.py
python3 -u tests/lab_git.py
if [[ "${RUNNER_ENVIRONMENT:-}" == github-hosted ]]; then
    /usr/bin/python3 -u tests/lab_ssh_git.py
fi
python3 -u tests/lab_cleanup.py
python3 -u tests/lab_examples.py
python3 -u tests/lab_external.py
python3 -u tests/lab_registry.py
"${installer[@]}" sh "$channel/install.sh" panel --local --profile all > "$scratch/reinstall"
grep -q 'Настройки владельца сохранены' "$scratch/reinstall"
if [[ "${RUNNER_ENVIRONMENT:-}" == github-hosted ]]; then
    before_policy=$(sudo sha256sum /etc/arivo/permissions.json)
    "${installer[@]}" sh "$channel/install.sh" panel --local --with-tools > "$scratch/with-tools"
    grep -q 'Основные инструменты' "$scratch/with-tools"
    for binary_tool in /usr/bin/git /usr/bin/ssh /usr/bin/ssh-keygen /usr/bin/ssh-keyscan /usr/bin/restic /usr/sbin/smartctl; do
        test -x "$binary_tool"
    done
    sudo docker compose version
    sudo docker buildx version
    "${installer[@]}" sh "$channel/install.sh" panel --local --with-tools > "$scratch/repeat-tools"
    if grep -q 'Установить или запустить' "$scratch/repeat-tools"; then
        echo 'A second installation still requests installed tools' >&2
        exit 1
    fi
    [[ "$before_policy" == "$(sudo sha256sum /etc/arivo/permissions.json)" ]]
    echo 'ok  installer_tools_preflight_skips_installed_packages_preserves_permissions'
fi
# Restic configuration and the index live outside the update snapshots.
sudo find /var/lib/arivo-executor/recovery -maxdepth 1 -type f -name '*.json' -exec sha256sum {} + > "$scratch/backup-metadata" 2>/dev/null || sudo test ! -d /var/lib/arivo-executor/recovery
# Sign a test executable that fails its service health check.
cat > "$scratch/bad" <<'STUB'
#!/bin/sh
if [ "$1" = --version ]; then echo "arivo 999.0.0"; exit 0; fi
exit 1
STUB
chmod 700 "$scratch/bad"
sh packaging/package.sh "$scratch/bad" "$scratch/test.pem" "$channel" "file://$channel"
if "${installer[@]}" arivo update; then echo "Failed release reported success"; exit 1; fi
"${installer[@]}" arivo update status > "$scratch/after.json"
python3 -c 'import json,sys; assert json.load(open(sys.argv[1]))["last"]["state"] == "reverted"' "$scratch/after.json"
cmp "$binary" /usr/local/bin/arivo
curl -fsS http://127.0.0.1:8731/healthz
echo "ok  signed_installer_and_automatic_rollback"
sudo test -s /var/lib/arivo-executor/update-recovery/arivo.sqlite
if [[ -s "$scratch/backup-metadata" ]]; then
    sudo sha256sum --status -c "$scratch/backup-metadata"
    echo "ok  failed_start_keeps_backup_repository_configuration"
fi
# Restore the functional test channel before exercising the standalone uninstaller.
sh packaging/package.sh "$binary" "$scratch/test.pem" "$channel" "file://$channel"
python3 -u tests/lab_uninstall.py "$channel/uninstall.sh"

# Both installer choices must work through a real terminal despite the curl pipe.
for choice in 2 1; do
    printf 'invalid\n1\ninvalid\n1\ninvalid\n%s\na\n\n\n' "$choice" | script -qec "curl -fsSL file://$channel/install.sh | sh" /dev/null > "$scratch/tty"
    grep -q 'Основные инструменты' "$scratch/tty"
    grep -q 'Прокси сайтов · Caddy' "$scratch/tty"
    grep -q 'Способ установки' "$scratch/tty"
    grep -q 'Разрешить всё' "$scratch/tty"
    sudo grep -q '"unlimited-writes"' /etc/arivo/permissions.json
    grep -q 'Ваш выбор' "$scratch/tty"
    test "$(sudo cat /etc/arivo/panel-mode)" = native
    grep -q 'http://localhost:8731' "$scratch/tty"
    if [[ "$choice" == 1 ]]; then
        grep -q 'Панель в локальной сети' "$scratch/tty"
        sudo grep -q '^ARIVO_LAN=auto' /etc/arivo/panel.env
    else
        if grep -q 'Панель в локальной сети' "$scratch/tty" || sudo grep -q '^ARIVO_LAN=' /etc/arivo/panel.env; then
            echo 'Unexpected private listener after choosing localhost'; exit 1
        fi
    fi
    "${installer[@]}" arivo uninstall --yes >/dev/null
    test ! -e /etc/arivo
done
echo 'ok  interactive_curl_offers_localhost_only_or_private_https'

# The minimal panel container runs the statically linked release binary.
# The coverage executable uses the host's dynamic loader.
if [[ "${ARIVO_CONTAINER_TEST:-}" == yes ]]; then
    # Offline guests lose the cache when the previous installation is removed.
    # Arivo verifies the archive against the pinned checksum before using it.
    if [[ "${ARIVO_LAB_VM:-}" == yes && "$(hostname)" == arivo-lab-* && -f "$HOME/caddy.tar.gz" ]]; then
        sudo install -d -m 0700 /var/lib/arivo-executor
        sudo install -m 0600 "$HOME/caddy.tar.gz" /var/lib/arivo-executor/caddy.tar.gz
    fi
    python3 -u tests/lab_panel_container.py "$channel/install.sh"
fi
