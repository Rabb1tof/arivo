#!/usr/bin/env bash
# Keep LLVM profiles outside Arivo's data directories so uninstall can be
# tested with the same instrumented executable as the installation.
set -euo pipefail
[[ "${GITHUB_ACTIONS:-}" == true && "${RUNNER_ENVIRONMENT:-}" == github-hosted ]]
[[ ! -e /etc/arivo && ! -e /var/lib/arivo ]]
# Thousands of raw profiles can fill /run and prevent systemd from
# reloading units. Use disk outside the installation and PrivateTmp.
cli=$(sudo mktemp -d /var/lib/arivo-ci.XXXXXXXX)
sudo chown "$(id -u):$(id -g)" "$cli"
chmod 1733 "$cli"
trap 'sudo rm -rf -- "$cli"' EXIT
export ARIVO_CLI_PROFILE="$cli/cli-%m-%p.profraw"
dest=$(realpath "$2")
# Keep all LLVM counters and use the original ELF for the source map. The
# unstripped debug symbol table alone exceeds the normal installer budget.
app="$dest/coverage-app"
strip --strip-unneeded -o "$app" "$(realpath "$1")"
test "$(stat -c %s "$app")" -le 67108864
chmod 0755 "$app"
for unit in arivo-broker@.service arivo.service; do
    dropin="/run/systemd/system/$unit.d"
    sudo install -d "$dropin"
    printf '%s\n' '[Service]' "ReadWritePaths=$cli" "Environment=LLVM_PROFILE_FILE=$cli/service-%%m-%%p.profraw" |
        sudo tee "$dropin/coverage.conf" >/dev/null
done
suite=${3:-all}
ARIVO_INSTALLED_UI=yes bash tests/ci_install.sh "$app" "$suite"
if [[ $suite == all ]]; then
    [[ ! -e /etc/arivo && ! -e /var/lib/arivo ]]
    for mode in none caddy traefik; do
        bash tests/ci_proxy.sh "$app" "$mode"
    done
fi
[[ ! -e /etc/arivo && ! -e /var/lib/arivo ]]
mkdir -p "$dest/services"
sudo find "$cli" -maxdepth 1 -type f -name '*.profraw' -size +0 -print0 |
    sudo tar -c --null -T - | tar -xf - --no-same-owner -C "$dest/services"
test -n "$(find "$dest/services" -name 'service-*.profraw' -print -quit)"
