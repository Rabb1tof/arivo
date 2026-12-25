#!/bin/sh
# Root-owned systemd launcher. The container runs the signed, read-only host
# binary as the same unprivileged user as the native service.
set -eu
umask 077
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
unset DOCKER_CONTEXT DOCKER_HOST DOCKER_CONFIG DOCKER_TLS_VERIFY DOCKER_CERT_PATH
export DOCKER_HOST=unix:///var/run/docker.sock
[ "$(id -u)" = 0 ] || exit 1
action=${1:-run}
receipt=/etc/arivo/container-id
name=arivo-panel
fail() { printf 'Arivo: %s\n' "$1" >&2; exit 1; }

if [ ! -f "$receipt" ]; then
    case "$action" in
      prepare)
        if docker container inspect "$name" >/dev/null 2>&1; then
            fail 'Имя arivo-panel занято. Существующий контейнер оставлен без изменений.'
        fi
        cat /proc/sys/kernel/random/uuid > "$receipt" ;;
      clean|stop|check) exit 0 ;;
      *) fail 'Не найден идентификатор установки.' ;;
    esac
fi
id=$(cat "$receipt")
printf '%s\n' "$id" | grep -Eq '^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$' || fail 'Некорректный идентификатор установки.'
image=arivo-panel-base:$id
label='io.arivo.panel.owner'
docker info --format '{{.ServerVersion}}' >/dev/null || fail 'Недоступен локальный Docker.'
current=$(docker container inspect -f '{{.Id}}' "$name" 2>/dev/null || true)
if [ -n "$current" ]; then
    [ "$(docker container inspect -f '{{index .Config.Labels "io.arivo.panel.owner"}}' "$current")" = "$id" ] ||
        fail 'Контейнер arivo-panel не принадлежит этой установке.'
fi
if docker image inspect "$image" >/dev/null 2>&1; then
    [ "$(docker image inspect -f '{{index .Config.Labels "io.arivo.panel.owner"}}' "$image")" = "$id" ] ||
        fail 'Имя образа панели занято.'
elif [ "$action" = run ] || [ "$action" = prepare ]; then
    # A small local base with no OS, Docker client or registry dependency.
    # Upgrades replace the mounted executable while the container is stopped.
    tar -cf - --files-from /dev/null | docker image import --change "LABEL $label=$id" - "$image" >/dev/null
fi
case "$action" in
    check) exit 0 ;;
    stop|clean)
        if [ -n "$current" ]; then
            docker stop --time 12 "$current" >/dev/null
            if docker container inspect "$current" >/dev/null 2>&1; then
                docker rm "$current" >/dev/null || ! docker container inspect "$current" >/dev/null 2>&1
            fi
        fi
        if [ "$action" = clean ]; then
            if docker image inspect "$image" >/dev/null 2>&1; then docker image rm "$image" >/dev/null; fi
            rm -f -- "$receipt"
        fi
        exit 0 ;;
    run|prepare) ;;
    *) exit 2 ;;
esac
binary=${2:-/usr/local/bin/arivo}
user="$(id -u arivo):$(id -g arivo)"
set -- docker run --rm --pull=never --read-only --cap-drop=ALL --security-opt=no-new-privileges:true \
    --user "$user" --network host --cgroupns=host --pids-limit 64 \
    --mount "type=bind,src=$binary,dst=/arivo,readonly" \
    --mount type=bind,src=/var/lib/arivo,dst=/var/lib/arivo \
    --mount type=bind,src=/etc/os-release,dst=/etc/os-release,readonly \
    --tmpfs /tmp:rw,noexec,nosuid,nodev,size=16m,mode=1777 \
    --hostname "$(hostname)" --workdir /var/lib/arivo --env HOME=/var/lib/arivo
if [ "$action" = prepare ]; then
    [ "$("$@" "$image" /arivo --version)" = "$("$binary" --version)" ] || fail 'Не удалось проверить запуск панели внутри Docker.'
    exit 0
fi
[ -S /run/arivo-executor.sock ] || fail 'Недоступен исполнитель Arivo.'
[ -z "$current" ] || fail 'Контейнер панели уже существует.'
# Minimal systems without a default route may still have a private LAN.
if command -v ip >/dev/null 2>&1; then
    fallback=$(ip -o -4 addr show up scope global | awk '$2 ~ /^(en|eth|wl)/ {split($4,a,"/"); ip=a[1]; n++} END {if(n==1) print ip}')
    if [ -n "$fallback" ]; then set -- "$@" --env "ARIVO_FALLBACK_IPV4=$fallback"; fi
fi
if [ -d /etc/ssl/certs ]; then set -- "$@" --mount type=bind,src=/etc/ssl/certs,dst=/etc/ssl/certs,readonly; fi
exec "$@" --name "$name" --label "$label=$id" --env-file /etc/arivo/panel.env \
    --env ARIVO_BROKER=/run/arivo-executor.sock \
    --mount type=bind,src=/run/arivo-executor.sock,dst=/run/arivo-executor.sock,readonly \
    --log-driver local --log-opt max-size=5m --log-opt max-file=2 "$image" /arivo serve
