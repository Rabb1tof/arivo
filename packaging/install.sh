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
[ "$role" = panel ] || [ "$role" = agent ] || exit 1
[ -f "$source_bin" ] || exit 1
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
if [ -e /etc/arivo/role ] && [ "$(cat /etc/arivo/role)" != "$role" ]; then
    echo 'На этой машине уже установлена другая роль Arivo.' >&2; exit 1
fi
printf '%s\n' "$role" >/etc/arivo/role
dest=/usr/local/bin/arivo
if [ ! -e "$dest" ] || ! cmp -s "$source_bin" "$dest"; then
    install -m 0755 "$source_bin" "$dest.next"
    if [ -e "$dest" ]; then cp -p "$dest" /var/lib/arivo-executor/arivo.previous; fi
    mv -f "$dest.next" "$dest"
fi
system_units=/etc/systemd/system
# A repeated bootstrap on the same release should not invalidate the user's
# session or use up systemd's service start limit.
previous_unit=''
if [ "$role" = panel ] && [ -f /etc/arivo/panel.env ] && [ -f "$system_units/arivo.service" ]; then
    pid=$(systemctl show arivo.service --property=MainPID --value 2>/dev/null || true)
    if [ -n "$pid" ] && [ "/proc/$pid/exe" -ef "$dest" ] &&
        "$dest" health --config /etc/arivo/panel.env 2>/dev/null; then
        previous_unit=$(sha256sum "$system_units/arivo.service")
    fi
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
chmod 0644 "$system_units/arivo-broker.socket" "$system_units/arivo-broker@.service" "$system_units/$service.service"
config=/etc/arivo/$role.env
if [ ! -f "$config" ]; then
    if [ "$role" = panel ]; then
        printf 'ARIVO_LISTEN=127.0.0.1:%s\n' "$port" > "$config"
        if [ -n "$lan_host" ]; then
            printf 'ARIVO_LAN=%s\n' "$lan_host" >> "$config"
        elif [ -n "$address" ]; then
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
ExecStartPost=-+/bin/systemctl kill --kill-whom=main --signal=HUP arivo.service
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
            if systemctl start arivo-cert.service; then
                case "$address" in *:*) listen='[::]'; host="[$address]";; *) listen=0.0.0.0; host="$address";; esac
                printf 'ARIVO_LISTEN=%s:%s\nARIVO_ORIGIN=https://%s:%s\nARIVO_CERT=/var/lib/arivo/tls/cert.pem\nARIVO_KEY=/var/lib/arivo/tls/key.pem\n' "$listen" "$port" "$host" "$port" > "$config"
                printf 'ARIVO_INTERNAL_PORT=%s\n' "$internal_port" >> "$config"
                systemctl enable --now arivo-cert.timer
            else
                echo 'HTTPS по IP недоступен. Используем закрытый вход через SSH.' >&2
            fi
        fi
    else
        touch "$config"
    fi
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
if [ "$role" = agent ]; then echo "Агент запущен."; exit 0; fi
port=$(sed -n 's/^ARIVO_LISTEN=.*://p' "$config")
url=$(sed -n 's/^ARIVO_ORIGIN=//p' "$config")
n=0
until "$dest" health --config "$config" 2>/dev/null; do
    n=$((n+1))
    [ "$n" -lt 25 ] || { echo 'Ошибка при запуске. Проверьте journalctl -u arivo.' >&2; exit 1; }
    sleep 1
done
printf '\nArivo установлена\n\n'
if [ -n "$url" ]; then
    printf 'Панель          %s\n' "$url"
    printf 'Для доступа из браузера порт %s должен быть доступен извне.\n' "$port"
else
    user=$(printf '%s' "${SUDO_USER:-}" 2>/dev/null || true)
    [ -n "$user" ] || user=root
    host=$(printf '%s' "${SSH_CONNECTION:-}" 2>/dev/null | awk '{print $3}' || true)
    [ -n "$host" ] || host=$(hostname -I | awk '{print $1}')
    printf 'На этом компьютере      http://localhost:%s\n' "$port"
    if grep -q '^ARIVO_LAN=' "$config"; then
        curl -qfsS --noproxy '*' --max-time 4 "http://127.0.0.1:$port/lan.txt" || printf 'Проверьте доступ командой sudo arivo lan --status\n'
    fi
    printf '\nДля удалённого входа через SSH при необходимости:\n  ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:%s:127.0.0.1:%s %s@%s\n\n' "$port" "$port" "$user" "$host"
fi
if code=$(runuser -u arivo -- "$dest" setup-code 2>/dev/null); then
    printf 'Код владельца   %s\nСрок действия   10 минут\n' "$code"
else
    echo 'Настройки владельца сохранены.'
fi
