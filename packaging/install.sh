#!/bin/sh
# Invoked by the verified binary. Values are passed as argv, never interpolated
# into shell source. This script can also install an offline build.
set -eu
umask 077
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
[ "$(id -u)" -eq 0 ] || { echo "Для установки нужен sudo." >&2; exit 1; }
[ -d /run/systemd/system ] && [ -f /sys/fs/cgroup/cgroup.controllers ] || {
    echo 'Нужны Linux с systemd и cgroup v2.' >&2; exit 1;
}
source_bin=$1
port=$2
address=$3
role=$4
internal_port=$5
lan_host=${6:-}
mode=${7:-native}
launcher=${8:-}
dependencies=${9:-}
challenge_port=${10:-0}
ssh_host=${11:-}
ssh_port=${12:-22}
proxy=${13:-caddy}
http_ip=${14:-}
permissions=${15:-}
reinstall_ready=${16:-}
case "$proxy" in caddy|traefik|none) ;; *) exit 2;; esac
arivo_new_acme=''
arivo_new_https=''
arivo_open_https=''
ip_change=''
[ "$role" = panel ] || [ "$role" = agent ] || exit 1
[ -f "$source_bin" ] || exit 1
case "$role:$mode" in panel:native|panel:docker|agent:native) ;; *) exit 2 ;; esac
if [ -e /etc/arivo/role ] && [ "$(cat /etc/arivo/role)" != "$role" ]; then
    echo 'На этой машине уже установлена другая роль Arivo.' >&2; exit 1
fi
old_mode=native
if [ -f /etc/arivo/panel-mode ]; then old_mode=$(cat /etc/arivo/panel-mode); fi
if [ -e /etc/arivo/role ] && ! cmp -s "$source_bin" /usr/local/bin/arivo; then
    [ "$old_mode" = "$mode" ] && [ -n "$reinstall_ready" ] || {
        echo 'Сначала обновите Arivo в текущем режиме подписанным установщиком. Затем смените режим отдельно.' >&2
        exit 1
    }
fi
if [ "$mode" = docker ]; then
    [ -n "$launcher" ] && [ -n "$dependencies" ] || exit 1
    /bin/sh -ec "$dependencies" docker-install
fi
[ "$(df -Pk /var/lib | awk 'END{print $4}')" -ge 102400 ] || { echo 'Требуется 100 МиБ свободного места.' >&2; exit 1; }
if ! id arivo >/dev/null 2>&1; then
    useradd --system --user-group --home-dir /var/lib/arivo --no-create-home --shell /usr/sbin/nologin arivo
fi
[ "$(id -u arivo)" -ne 0 ] && [ "$(getent passwd arivo | cut -d: -f6)" = /var/lib/arivo ] || {
    echo 'Учётная запись arivo занята.' >&2; exit 1;
}
install -d -m 0700 -o arivo -g arivo /var/lib/arivo
install -d -m 0700 /var/lib/arivo-executor /etc/arivo
install -d -m 0755 /usr/local/bin /srv/arivo /srv/arivo/sources
dest=/usr/local/bin/arivo
system_units=/etc/systemd/system
panel_unit=$system_units/arivo.service
docker_runner=/etc/arivo/panel-container
next=$dest
if [ ! -e "$dest" ] || ! cmp -s "$source_bin" "$dest"; then
    install -m 0755 "$source_bin" "$dest.next"
    next=$dest.next
fi

# Probe Docker while the previous panel is still serving requests. A failed
# mode change restores the owner, service definition and original executable.
backup=''
created=''
restore_ip_access() {
    systemctl disable --now arivo-cert.timer >/dev/null 2>&1 || true
    arivo_ufw_rollback
    printf 'ARIVO_LISTEN=127.0.0.1:%s\n' "$port" > "$config"
    ip_change=''
    echo 'Настройки HTTPS не применены. Сохраняем закрытый вход через SSH.' >&2
}
finish_install() {
    result=$?
    trap - EXIT
    set +e
    if [ "$result" -ne 0 ]; then
        if [ -n "$ip_change" ];then
            restore_ip_access
            if [ -z "$backup" ];then systemctl restart arivo.service;fi
        else
            arivo_ufw_rollback
        fi
        if [ -n "$backup" ]; then
            systemctl stop arivo.service >/dev/null 2>&1
            cp -p "$backup/unit" "$panel_unit"
            if [ -e "$backup/runner" ]; then cp -p "$backup/runner" "$docker_runner"; fi
            printf '%s\n' "$old_mode" >/etc/arivo/panel-mode
            systemctl daemon-reload && systemctl start arivo.service
        fi
        if [ -n "$created" ]; then /bin/sh -ec "$launcher" panel-container clean; fi
    fi
    if [ -n "$backup" ]; then
        rm -f -- "$backup/unit" "$backup/runner"
        rmdir "$backup"
    fi
    if [ "$next" != "$dest" ]; then rm -f -- "$next"; fi
    exit "$result"
}
trap finish_install EXIT
if [ "$mode" = docker ]; then
    if [ ! -e /etc/arivo/container-id ]; then created=yes; fi
    /bin/sh -ec "$launcher" panel-container prepare "$next"
elif [ "$old_mode" = docker ]; then
    /bin/sh -ec "$launcher" panel-container check
fi
previous_unit=''
if [ "$role" = panel ] && [ -f /etc/arivo/panel.env ] && [ -f "$panel_unit" ]; then
    if [ "$old_mode" != "$mode" ]; then
        saved=$(mktemp -d /etc/arivo/mode.XXXXXXXX)
        cp -p "$panel_unit" "$saved/unit"
        if [ -e "$docker_runner" ]; then cp -p "$docker_runner" "$saved/runner"; fi
        backup=$saved
        systemctl stop arivo.service
    elif [ "$next" = "$dest" ]; then
        # A same-version reinstall must not invalidate an owner's active session.
        if [ "$mode" = docker ]; then
            pid=$(docker container inspect -f '{{.State.Pid}}' arivo-panel 2>/dev/null || true)
        else
            pid=$(systemctl show arivo.service --property=MainPID --value 2>/dev/null || true)
        fi
        if [ -n "$pid" ] && [ "/proc/$pid/exe" -ef "$dest" ] &&
            "$dest" health --config /etc/arivo/panel.env 2>/dev/null; then
            previous_unit=$(sha256sum "$panel_unit")
        fi
    fi
fi
if [ ! -e /etc/arivo/permissions.json ]; then
    [ -n "$permissions" ] || permissions='{"schema":1,"enabled":[],"review":true}'
    settings_tmp=$(mktemp /etc/arivo/permissions.XXXXXXXX)
    printf '%s\n' "$permissions" >"$settings_tmp"
    chmod 0600 "$settings_tmp"
    # Never overwrite a simultaneous decision by the administrator.
    ln "$settings_tmp" /etc/arivo/permissions.json || [ -f /etc/arivo/permissions.json ]
    rm -f "$settings_tmp"
fi
printf '%s\n' "$role" >/etc/arivo/role
if [ "$next" != "$dest" ]; then
    if [ -e "$dest" ]; then cp -p "$dest" /var/lib/arivo-executor/arivo.previous; fi
    mv -f "$next" "$dest"
fi
cat > "$system_units/arivo-broker.socket" <<'SOCKET'
[Unit]
Description=Arivo local operation socket
[Socket]
ListenStream=/run/arivo-executor.sock
SocketUser=arivo
SocketMode=0600
Accept=yes
MaxConnections=16
RemoveOnStop=yes
[Install]
WantedBy=sockets.target
SOCKET
cat > "$system_units/arivo-broker@.service" <<UNIT
[Unit]
Description=Arivo single operation
[Service]
Type=exec
ExecStart=/usr/local/bin/arivo broker --uid $(id -u arivo)
StandardInput=socket
StandardOutput=socket
StandardError=journal
# Skip routine start/stop notices from PID 1 on every socket connection.
# Keep the broker's stderr and systemd failures in the journal.
SyslogLevel=notice
LogLevelMax=notice
UMask=0077
ProtectHome=true
PrivateTmp=true
NoNewPrivileges=true
RestrictSUIDSGID=true
ProtectKernelTunables=true
ProtectKernelModules=true
LimitCORE=0
TasksMax=96
UNIT
service=arivo
command=serve
if [ "$role" = agent ]; then service=arivo-agent; command=agent; fi
if [ "$mode" = docker ]; then
    printf '%s\n' "$launcher" > "$docker_runner"
    chmod 0700 "$docker_runner"
    cat > "$panel_unit" <<'UNIT'
[Unit]
Description=Arivo panel
Wants=network-online.target docker.service
Requires=arivo-broker.socket
After=network-online.target docker.service arivo-broker.socket
PartOf=docker.service arivo-broker.socket
[Service]
Type=exec
ExecStart=/bin/sh /etc/arivo/panel-container run
ExecStop=/bin/sh /etc/arivo/panel-container stop
ExecReload=/bin/kill -HUP $MAINPID
RuntimeDirectory=arivo-panel
RuntimeDirectoryMode=0700
Environment=HOME=/run/arivo-panel
UMask=0077
Restart=on-failure
RestartSec=4
TimeoutStopSec=30
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
LimitCORE=0
[Install]
WantedBy=multi-user.target
UNIT
else
cat > "$system_units/$service.service" <<UNIT
[Unit]
Description=Arivo $role
Wants=network-online.target arivo-broker.socket
After=network-online.target arivo-broker.socket
[Service]
Type=exec
User=arivo
Group=arivo
EnvironmentFile=/etc/arivo/$role.env
Environment=ARIVO_BROKER=/run/arivo-executor.sock
ExecStart=/usr/local/bin/arivo $command
ExecReload=/bin/kill -HUP \$MAINPID
StateDirectory=arivo
StateDirectoryMode=0700
RuntimeDirectory=arivo
RuntimeDirectoryMode=0700
WorkingDirectory=/var/lib/arivo
UMask=0077
Restart=on-failure
RestartSec=3
TimeoutStopSec=15
NoNewPrivileges=true
CapabilityBoundingSet=
PrivateTmp=true
PrivateDevices=true
ProtectSystem=strict
ProtectHome=true
ProtectKernelTunables=true
ProtectControlGroups=true
ProtectKernelModules=true
ProtectKernelLogs=true
LockPersonality=true
RestrictSUIDSGID=true
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
LimitCORE=0
TasksMax=64
LogRateLimitIntervalSec=30s
LogRateLimitBurst=80
[Install]
WantedBy=multi-user.target
UNIT
fi
chmod 0644 "$system_units/arivo-broker.socket" "$system_units/arivo-broker@.service" "$system_units/$service.service"
config=/etc/arivo/$role.env
gateway=/var/lib/arivo-executor/gateway
if [ ! -e "$gateway" ];then
    printf '%s\n' "$proxy" > "$gateway"
fi
if [ ! -f "$config" ]; then
    if [ "$role" = panel ]; then
        printf 'ARIVO_LISTEN=127.0.0.1:%s\n' "$port" > "$config"
        if [ -n "$lan_host" ]; then
            printf 'ARIVO_LAN=%s\n' "$lan_host" >> "$config"
        elif [ -n "$http_ip" ] && [ "$proxy" = none ];then
            printf 'ARIVO_HTTP_IP=%s\n' "$http_ip" >> "$config"
        fi
    else
        touch "$config"
    fi
fi
# A failed public setup leaves a working loopback listener. Only a verified
# default config may be retried. Never replace a custom listener or LAN policy.
if [ "$role" = panel ] && [ -n "$address" ] && [ "$(cat "$config")" = "ARIVO_LISTEN=127.0.0.1:$port" ]; then
    cat > "$system_units/arivo-cert.service" <<UNIT
[Unit]
Description=Renew Arivo IP certificate
After=network-online.target
[Service]
Type=oneshot
User=arivo
Group=arivo
UMask=0077
RuntimeDirectory=arivo-challenges
RuntimeDirectoryMode=0755
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/arivo
ProtectHome=true
PrivateTmp=true
ExecStart=/usr/local/bin/arivo certificate $address
ExecStartPost=-+/bin/sh -c 'if /usr/bin/grep -q "^ARIVO_CERT=" /etc/arivo/panel.env; then /bin/systemctl kill --kill-whom=main --signal=HUP arivo.service; fi'
LimitCORE=0
TimeoutStartSec=150
UNIT
    cat > "$system_units/arivo-cert.timer" <<'TIMER'
[Unit]
Description=Daily Arivo certificate check
[Timer]
OnCalendar=daily
Persistent=true
RandomizedDelaySec=1h
[Install]
WantedBy=timers.target
TIMER
    chmod 0644 "$system_units/arivo-cert.service" "$system_units/arivo-cert.timer"
    systemctl daemon-reload
    printf 'Публичный адрес панели · https://%s:%s\n' "$address" "$port"
    if [ "$challenge_port" = 0 ];then
        echo 'TCP 80 и 443 заняты. Для проверки IP освободите один из портов или используйте домен с существующим прокси.' >&2
    elif ! arivo_ufw_offer;then
        echo 'Нет разрешения на изменение UFW или правило не удалось добавить. Остаётся вход через SSH.' >&2
    elif systemctl start arivo-cert.service;then
        case "$address" in *:*) listen='[::]'; host="[$address]";; *) listen=0.0.0.0; host="$address";; esac
        ip_change=yes
        previous_unit=''
        printf 'ARIVO_LISTEN=%s:%s\nARIVO_ORIGIN=https://%s:%s\nARIVO_CERT=/var/lib/arivo/tls/cert.pem\nARIVO_KEY=/var/lib/arivo/tls/key.pem\n' "$listen" "$port" "$host" "$port" > "$config"
        printf 'ARIVO_INTERNAL_PORT=%s\n' "$internal_port" >> "$config"
    else
        printf 'Сертификат не получен. Проверьте входящий TCP %s для %s и исходящий TCP 443, включая ограничения провайдера.\n' "$challenge_port" "$address" >&2
        echo 'Подробности: sudo journalctl -u arivo-cert.service -n 20 --no-pager' >&2
    fi
    if [ -z "$ip_change" ];then arivo_ufw_rollback;fi
fi
systemctl daemon-reload
systemctl enable --now arivo-broker.socket
if [ "$role" = agent ] && [ ! -s /var/lib/arivo/agent.json ]; then
    echo "Агент установлен. Выполните sudo arivo join с приглашением панели."
    exit 0
fi
systemctl enable "$service.service"
if [ -n "$previous_unit" ] && [ "$previous_unit" = "$(sha256sum "$system_units/$service.service")" ]; then
    systemctl start "$service.service"
else
    systemctl restart "$service.service"
fi
if [ "$role" = agent ]; then
    if [ -n "$reinstall_ready" ]; then
        sleep 2
        systemctl is-active --quiet "$service.service"
        : >"$reinstall_ready"
    fi
    echo "Агент запущен."
    exit 0
fi
port=$(sed -n 's/^ARIVO_LISTEN=.*://p' "$config")
panel_ready() {
    n=0
    until "$dest" health --config "$config" 2>/dev/null; do
        n=$((n+1))
        [ "$n" -lt 25 ] || return 1
        sleep 1
    done
}
if [ -n "$ip_change" ];then
    if ! panel_ready || ! systemctl enable --now arivo-cert.timer;then
        restore_ip_access
        systemctl restart arivo.service
    elif [ -n "$arivo_open_https" ];then
        if arivo_ufw_add https "$port";then
            arivo_new_https=yes
        else
            restore_ip_access
            systemctl restart arivo.service
        fi
    fi
fi
panel_ready || { echo 'Ошибка при запуске. Проверьте journalctl -u arivo.' >&2; exit 1; }
[ -z "$reinstall_ready" ] || : >"$reinstall_ready"
url=$(sed -n 's/^ARIVO_ORIGIN=//p' "$config")
if [ "$mode" = native ] && [ "$old_mode" = docker ]; then
    /bin/sh -ec "$launcher" panel-container clean
    rm -f -- "$docker_runner"
fi
printf '%s\n' "$mode" >/etc/arivo/panel-mode
printf '\nArivo установлена\n'
case "$proxy" in
    none) echo 'Без прокси. Порт приложения доступен на localhost сервера. Прямой доступ по IP включается отдельно.' ;;
    caddy) echo 'Прокси сайтов · Caddy, запуск по требованию.' ;;
    traefik) echo 'Прокси сайтов · Traefik, запуск по требованию.' ;;
esac
if [ "$mode" = docker ]; then
    printf 'Панель в Docker · контейнер arivo-panel. Исполнитель работает на сервере.\n\n'
else
    printf 'Нативная панель · служба arivo.service.\n\n'
fi
if [ -n "$url" ]; then
    printf 'Панель          %s\n' "$url"
    printf 'Для доступа из браузера порт %s должен быть доступен извне.\n' "$port"
else
    user=$(printf '%s' "${SUDO_USER:-}" 2>/dev/null || true)
    [ -n "$user" ] || user=root
    host=$ssh_host
    [ -n "$host" ] || host=$(hostname -I | awk '{print $1}')
    if [ -n "$address" ];then
        printf 'Панель работает на сервере. Публичный HTTPS не включён. Повторить без удаления: sudo arivo install --public-ip %s\n' "$address"
    fi
    printf 'На самом сервере      http://localhost:%s\n' "$port"
    if grep -q '^ARIVO_HTTP_IP=' "$config"; then
        plain=$(sed -n 's/^ARIVO_HTTP_IP=//p' "$config")
        printf 'Вход по IP           http://%s:%s\n' "$plain" "$port"
        echo 'Внимание! HTTP не шифрует пароль и сеанс. В открытой сети войдите через SSH.'
        if [ -n "$http_ip" ] && command -v ufw >/dev/null 2>&1; then
            address=$plain
            arivo_ufw_status=$(LC_ALL=C ufw status verbose 2>/dev/null || true)
            if printf '%s\n' "$arivo_ufw_status" | grep -q '^Status: active$' &&
                ! printf '%s\n' "$arivo_ufw_status" | grep -q '^Default: allow (incoming)' &&
                [ "$(arivo_ufw_needed "$port")" = missing ]; then
                reply=''
                if [ -t 0 ];then
                    printf 'Разрешить в UFW вход по незашифрованному HTTP на %s TCP %s с любого адреса? [y/N] ' "$address" "$port"
                    IFS= read -r reply || reply=''
                fi
                case "$reply" in
                    y|Y|yes|YES|Да|да) arivo_ufw_add http "$port" || echo 'Проверьте правила UFW' >&2;;
                    *) echo 'UFW оставлен без изменений. Для доступа используйте SSH.';;
                esac
            fi
        fi
    fi
    if grep -q '^ARIVO_LAN=' "$config"; then
        curl -qfsS --noproxy '*' --max-time 4 "http://127.0.0.1:$port/lan.txt" || printf 'Проверьте доступ командой sudo arivo lan --status\n'
    fi
    printf '\nНа своём ПК откройте SSH-туннель и оставьте терминал открытым:\n  ssh -N -p %s -o ExitOnForwardFailure=yes -L 127.0.0.1:%s:127.0.0.1:%s %s@%s\n' "$ssh_port" "$port" "$port" "$user" "$host"
    printf 'Затем откройте http://localhost:%s в браузере на ПК.\n\n' "$port"
fi
if code=$(runuser -u arivo -- "$dest" setup-code 2>/dev/null); then
    printf 'Код владельца   %s\nСрок действия   10 минут\nНовый код: sudo arivo setup-code. Действует только последний.\n' "$code"
else
    echo 'Настройки владельца сохранены.'
fi
