#!/usr/bin/env bash
# Ubuntu GitHub-hosted runners only. Do not change the host's apt sources.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted && $(id -u) != 0 ]]
bundle="$RUNNER_TEMP/lab-tools"

timed() {
    local label=$1 begin=$SECONDS
    shift
    "$@"
    echo "CI setup · $label · $((SECONDS-begin))s"
}

# APT validates the packages against its signed indexes. Retry only the
# download phase, never interrupt dpkg or change a machine-wide mirror.
prepare() {
    [[ $(dpkg --print-architecture) == amd64 ]]
    mkdir "$bundle"
    git rev-parse HEAD > "$bundle/revision"
    local work
    work=$(mktemp -d)
    cd "$work"
    if ! timeout 45s apt-get download busybox-static restic; then
        mkdir -p lists/partial retry
        local source="$work/ubuntu.list"
        local options=(-o "Dir::Etc::sourcelist=$source" -o Dir::Etc::sourceparts=-
                       -o "Dir::State::lists=$work/lists" -o Acquire::Languages=none -o Acquire::Retries=2)
        for pocket in noble noble-updates noble-security; do
            echo "deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] https://archive.ubuntu.com/ubuntu $pocket main universe"
        done > "$source"
        cd retry
        timed "Ubuntu indexes" apt-get "${options[@]}" -o APT::Update::Error-Mode=any update -qq
        apt-get "${options[@]}" download busybox-static restic
    fi
    dpkg-deb -x busybox-static_*.deb busy
    install -m 0755 "$(find busy -type f -name busybox -print -quit)" "$bundle/busybox"
    "$bundle/busybox" true
    cp restic_*.deb "$bundle/restic.deb"
    cd "$bundle"
    sha256sum busybox restic.deb revision > SHA256SUMS
    echo "manifest=$(sha256sum SHA256SUMS | cut -d' ' -f1)" >> "$GITHUB_OUTPUT"
}

verify() {
    local revision
    revision=$(git rev-parse HEAD)
    cd "$bundle"
    [[ ${LAB_MANIFEST:-} =~ ^[0-9a-f]{64}$ ]]
    [[ $(sha256sum SHA256SUMS | cut -d' ' -f1) == "$LAB_MANIFEST" ]]
    sha256sum busybox restic.deb revision | cmp - SHA256SUMS
    [[ $(cat revision) == "$revision" ]]
}

suite=$1
case "$suite" in
    prepare) timed "BusyBox and Restic" prepare; exit 0 ;;
    quality) packages=(restic python3-yaml python3-venv openssl openssh-client python3-apt dpkg-dev apt-utils gnupg) ;;
    catalog) packages=(openssl skopeo python3-yaml) ;;
    build) packages=(musl-tools) ;;
    published) packages=(ca-certificates curl openssl gzip coreutils python3 tar iproute2 passwd util-linux) ;;
    ssh) packages=(openssh-client openssh-server openssl libpam-systemd) ;;
    apps|data|core|server|lifecycle|proxy-caddy|proxy-traefik|proxy-none)
        (verify)
        packages=(openssl)
        case "$suite" in
            server) packages+=(openssh-client python3-apt python3-asyncssh python3-venv) ;;
            core) packages+=(python3-apt openssh-client) ;;
            apps) packages+=(openssh-client) ;;
        esac ;;
    *) echo "Unexpected package group: $suite" >&2; exit 2 ;;
esac

missing=()
for pkg in "${packages[@]}"; do
    if [[ $(dpkg-query -W -f='${db:Status-Status}' "$pkg" 2>/dev/null) != installed ]]; then
        missing+=("$pkg")
    fi
done
# Core and quality scan live package metadata. Server applies a real plan.
if [[ $suite == server || $suite == quality || $suite == core || ${#missing[@]} -gt 0 ]]; then
    timed "APT indexes" sudo apt-get -o Acquire::Languages=none -o Acquire::Retries=2 update -qq
fi
if (( ${#missing[@]} )); then
    timed "Install $suite" sudo apt-get install -y --no-install-recommends --no-upgrade "${missing[@]}"
fi
if [[ $suite == apps || $suite == data || $suite == core ]]; then
    # apt-get can fetch the same version from its preferred mirror even
    # when passed a local path. Install only the verified same-run file.
    timed "Local Restic" sudo dpkg --install "$bundle/restic.deb"
fi
case "$suite" in
    apps|data|core|quality) /usr/bin/restic version ;;
    server) /usr/bin/python3 -I -B -c 'import apt, asyncssh' ;;
    ssh) test -x /usr/sbin/sshd; command -v ssh ssh-keygen openssl ;;
esac
