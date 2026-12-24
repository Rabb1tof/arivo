#!/usr/bin/env bash
# This script only runs on a disposable hosted runner. Executables in the
# downloadable build job are never instrumented.
set -euo pipefail
[[ "${GITHUB_ACTIONS:-}" == true && "${RUNNER_ENVIRONMENT:-}" == github-hosted ]]
[[ ! -e /etc/arivo && ! -e /var/lib/arivo ]]
cli=$(mktemp -d)
chmod 1733 "$cli"
trap 'sudo rm -rf -- "$cli"' EXIT
export ARIVO_CLI_PROFILE="$cli/cli-%m-%p.profraw"
app=$(realpath "$1")
dest=$(realpath "$2")
sudo install -d -m 0700 /var/lib/arivo-executor/profiles
sudo install -d /run/systemd/system/arivo-broker@.service.d /run/systemd/system/arivo.service.d
printf '%s\n' '[Service]' 'Environment=LLVM_PROFILE_FILE=/var/lib/arivo/coverage-%%m-%%p.profraw' |
  sudo tee /run/systemd/system/arivo.service.d/coverage.conf >/dev/null
printf '%s\n' '[Service]' 'Environment=LLVM_PROFILE_FILE=/var/lib/arivo-executor/profiles/cov-%%m-%%p.profraw' |
  sudo tee /run/systemd/system/arivo-broker@.service.d/coverage.conf >/dev/null
ARIVO_INSTALLED_UI=yes bash tests/ci_install.sh "$app"
sudo systemctl stop arivo
mkdir -p "$dest/services"
sudo find "$cli" /var/lib/arivo-executor/profiles /var/lib/arivo -maxdepth 1 -type f -name '*.profraw' \
  -size +0 -print0 | sudo tar -c --null -T - | tar -xf - --no-same-owner -C "$dest/services"
test -n "$(find "$dest/services" -name '*.profraw' -print -quit)"
