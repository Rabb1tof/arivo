#!/usr/bin/env bash
# No package installation, daemon credentials, network or host firewall access.
set -euo pipefail
umask 077
if [[ "${GITHUB_ACTIONS:-}" != true || "${RUNNER_ENVIRONMENT:-}" != github-hosted ]]; then
    [[ "${ARIVO_LAB_VM:-}" == yes && "$(hostname)" == arivo-lab-* ]]
fi
[[ "$(id -u)" != 0 ]]
work=$(mktemp -d "$PWD/.ssh-jail.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
(
  cd "$work"
  packages=(fail2ban)
  if ! /usr/bin/python3 -I -B -c 'import asyncore' 2>/dev/null; then
    packages+=(python3-pyasyncore)
  fi
  apt-get download "${packages[@]}" >&2
  for package in *.deb; do dpkg-deb -x "$package" payload; done
)
sudo -n systemd-run --quiet --collect --wait --pipe --uid="$(id -u)" --gid="$(id -g)" \
  --property=PrivateNetwork=true --property=RestrictAddressFamilies=AF_UNIX \
  --property=ProtectSystem=strict --property=PrivateTmp=true --property=NoNewPrivileges=true \
  --property=RuntimeMaxSec=90s /usr/bin/python3 -I -B "$PWD/tests/ssh_protection_live.py" \
  "$work/payload" > "$work/sample.json"
test -s "$work/sample.json"
ARIVO_FAIL2BAN_SAMPLE="$work/sample.json" cargo test --locked --offline --all-targets -- \
  --ignored --exact ssh_protection::jail::tests::live_ubuntu_fail2ban_list_and_recovery
