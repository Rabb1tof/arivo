#!/bin/sh
# Only used for an explicit Docker installation. Never replace a working
# daemon, remove packages or change the owner's group memberships.
set -eu
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
unset DOCKER_CONTEXT DOCKER_HOST DOCKER_CONFIG DOCKER_TLS_VERIFY DOCKER_CERT_PATH
export DOCKER_HOST=unix:///var/run/docker.sock
[ "$(id -u)" = 0 ] || exit 1
fail() { printf 'Arivo: %s\n' "$1" >&2; exit 1; }
ready() {
    [ -x /usr/bin/docker ] && docker compose version >/dev/null 2>&1 && docker buildx version >/dev/null 2>&1
}
apt_has() {
    apt-cache show "$1" 2>/dev/null | grep -q '^Version:'
}
docker_apt_repo() {
    suite=${UBUNTU_CODENAME:-${VERSION_CODENAME:-}}
    case "$suite" in ''|*[!a-z0-9-]*) fail 'Не удалось определить версию дистрибутива.' ;; esac
    repo=/etc/apt/sources.list.d/arivo-docker.sources
    key=/etc/apt/keyrings/arivo-docker.asc
    [ ! -e "$repo" ] && [ ! -e "$key" ] || fail 'Проверьте доступность репозитория Docker.'
    install -d -m 0755 /etc/apt/keyrings
    work=$(mktemp -d)
    trap 'rm -f -- "$work/key" "$work/repo"; rmdir "$work"' EXIT
    curl -qfsSL --proto '=https' --proto-redir '=https' --max-time 40 --retry 2 \
        "https://download.docker.com/linux/$ID/gpg" -o "$work/key"
    printf 'Types: deb\nURIs: https://download.docker.com/linux/%s\nSuites: %s\nComponents: stable\nArchitectures: %s\nSigned-By: %s\n' \
        "$ID" "$suite" "$(dpkg --print-architecture)" "$key" > "$work/repo"
    install -m 0644 "$work/key" "$key"
    install -m 0644 "$work/repo" "$repo"
    apt-get update
}
if ! ready; then
    echo 'Устанавливаем недостающие компоненты Docker Engine, Compose и Buildx.'
    . /etc/os-release
    case "$ID" in
        ubuntu|debian)
            export DEBIAN_FRONTEND=noninteractive
            apt-get update
            if apt_has docker-ce && ! dpkg-query -W -f='${Status}' docker.io 2>/dev/null | grep -q 'ok installed'; then
                packages='docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin'
            elif apt_has docker.io && apt_has docker-buildx && apt_has docker-compose-v2; then
                packages='docker.io docker-buildx docker-compose-v2'
            elif apt_has docker.io && apt_has docker-buildx && dpkg --compare-versions "$(apt-cache show docker-compose 2>/dev/null | sed -n 's/^Version: //p' | head -n 1)" ge 2; then
                packages='docker.io docker-buildx docker-compose'
            else
                if [ -x /usr/bin/docker ]; then
                    fail 'Установите плагины Compose v2 и Buildx для существующего Docker. Текущий движок сохранён.'
                fi
                docker_apt_repo
                packages='docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin'
            fi
            apt-get install -y --no-install-recommends --no-remove $packages ;;
        fedora|rhel|centos|rocky|almalinux)
            distro="$ID"
            case "$ID" in rocky|almalinux) distro=centos ;; esac
            if ! dnf -q list --available docker-ce >/dev/null 2>&1 && [ ! -x /usr/bin/docker ]; then
                repo=/etc/yum.repos.d/arivo-docker.repo
                [ ! -e "$repo" ] || fail 'Проверьте доступность репозитория Docker.'
                tmp=$(mktemp)
                trap 'rm -f -- "$tmp"' EXIT
                curl -qfsSL --proto '=https' --proto-redir '=https' --max-time 40 --retry 2 \
                    "https://download.docker.com/linux/$distro/docker-ce.repo" -o "$tmp"
                install -m 0644 "$tmp" "$repo"
            fi
            dnf install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin ;;
        *) fail 'Установите Docker Engine, Compose v2 и Buildx или выберите нативный режим.' ;;
    esac
fi
ready || fail 'Нужны локальный Docker Engine, Compose v2 и Buildx.'
if ! docker info --format '{{.ServerVersion}}' >/dev/null 2>&1; then
    systemctl enable --now docker.service
fi
docker info --format 'Docker Engine {{.ServerVersion}}' || fail 'Не удалось подключиться к локальному Docker.'
if [ "${1:-}" != tools ] && [ ! -e /etc/arivo/container-id ] && docker container inspect arivo-panel >/dev/null 2>&1; then
    fail 'Имя arivo-panel занято. Переименуйте свой контейнер или выберите нативный запуск.'
fi
docker compose version
