# Helpers embedded in the signed installer, executor and uninstaller. Never enable UFW,
# change its defaults, or replace a rule owned by the operator.
arivo_firewall_dir=/etc/arivo
arivo_ufw_needed() {
    # Port-specific exceptions (including a restricted source), ranges, and
    # profiles are not safe to expand automatically. Inspect only this family.
    printf '%s\n' "$arivo_ufw_status" | awk -v port="$1" -v ip="$address" '
    BEGIN { family = index(ip, ":") != 0; result="missing" }
    / (ALLOW|LIMIT|REJECT|DENY) +IN / {
        sub(/ *#.*/, "")
        if ((index($0, "(v6)") || index($1, ":") && $1 !~ /^[0-9]+:[0-9]+(\/tcp)?$/) != family) next
        gsub(/ *\(v6\)/, "")
        open_rule = / ALLOW +IN +Anywhere *$/ && !/ on /
        sub(/ +(ALLOW|LIMIT|REJECT|DENY) +IN .*/, "")
        if ($1==ip) $1=$2
        if ($1 ~ /\/udp$/) next
        sub(/\/tcp$/, "", $1)
        if ($1 ~ /^[0-9]+$/) { if ($1==port && result!="restricted") result=open_rule?"existing":"restricted"; next }
        if ($1 ~ /^[0-9,:]+$/) {
            n=split($1,items,",")
            for(i=1;i<=n;i++){k=split(items[i],bounds,":"); if(port>=bounds[1]+0 && port<=bounds[k]+0 && result!="restricted")result=open_rule?"existing":"restricted"}
            next
        }
        if ($1 !~ /^[0-9.]+$/ && result=="missing") result="custom"
    }
    END { print result }'
}

arivo_ufw_remove() {
    arivo_receipt="$arivo_firewall_dir/ufw-$1"
    [ -f "$arivo_receipt" ] || return 0
    [ ! -L "$arivo_receipt" ] || return 1
    read -r arivo_ip arivo_port arivo_id < "$arivo_receipt" || return 1
    case "$arivo_ip" in *[!0-9a-fA-F.:]*|'') return 1;; esac
    case "$arivo_port" in *[!0-9]*|'') return 1;; esac
    case "$arivo_id" in *[!0-9a-f-]*|'') return 1;; esac
    arivo_note="Arivo-$1-$arivo_id"
    arivo_line="ufw allow to $arivo_ip port $arivo_port proto tcp comment '$arivo_note'"
    if ! arivo_existing=$(LC_ALL=C ufw show added); then return 1;fi
    if printf '%s\n' "$arivo_existing" |grep -Fxq "$arivo_line";then
        case "$arivo_ip" in *:*) arivo_any='::/0';; *) arivo_any='0.0.0.0/0';; esac
        LC_ALL=C ufw --force delete allow proto tcp from "$arivo_any" to "$arivo_ip" port "$arivo_port" comment "$arivo_note" >/dev/null || return 1
        printf 'Удалено правило Arivo · TCP %s для %s\n' "$arivo_port" "$arivo_ip"
    else
        printf 'Правило TCP %s переименовано или отсутствует. Правила UFW сохранены.\n' "$arivo_port" >&2
    fi
    rm -f -- "$arivo_receipt"
}

arivo_ufw_add() {
    # Recheck at the point of mutation. Never adopt an existing entry.
    arivo_ufw_status=$(LC_ALL=C ufw status verbose) || return 1
    printf '%s\n' "$arivo_ufw_status" | grep -q '^Status: active$' || return 1
    [ "$(arivo_ufw_needed "$2")" = missing ] || return 1
    arivo_receipt="$arivo_firewall_dir/ufw-$1"
    if [ -e "$arivo_receipt" ] || [ -L "$arivo_receipt" ];then
        echo 'Сохранилась прежняя запись UFW. Проверьте правила вручную.' >&2
        return 1
    fi
    arivo_id=$(cat /proc/sys/kernel/random/uuid) || return 1
    arivo_note="Arivo-$1-$arivo_id"
    case "$address" in *:*) arivo_any='::/0';; *) arivo_any='0.0.0.0/0';; esac
    printf '%s %s %s\n' "$address" "$2" "$arivo_id" > "$arivo_receipt" || return 1
    if ! LC_ALL=C ufw allow proto tcp from "$arivo_any" to "$address" port "$2" comment "$arivo_note";then
        arivo_ufw_remove "$1" || true
        return 1
    fi
    printf 'UFW · разрешён входящий TCP %s для %s\n' "$2" "$address"
}

arivo_ufw_offer() {
    arivo_new_acme=''
    arivo_new_https=''
    arivo_open_https=''
    command -v ufw >/dev/null 2>&1 || return 0
    arivo_ufw_status=$(LC_ALL=C ufw status verbose 2>/dev/null) || return 0
    printf '%s\n' "$arivo_ufw_status" | grep -q '^Status: active$' || return 0
    printf '%s\n' "$arivo_ufw_status" | grep -q '^Default: allow (incoming)' && return 0
    acme_state=$(arivo_ufw_needed "$challenge_port")
    ui_state=$(arivo_ufw_needed "$port")
    printf 'UFW включён. Для %s нужны входящие TCP %s (проверка и продление) и %s (панель по HTTPS).\n' "$address" "$challenge_port" "$port"
    if [ "$acme_state" = custom ] || [ "$ui_state" = custom ] || [ "$acme_state" = restricted ] || [ "$ui_state" = restricted ];then
        echo 'Обнаружены нестандартные правила UFW. Проверьте эти порты вручную. Arivo сохранит правила.'
    fi
    arivo_ports=''
    if [ "$acme_state" = missing ];then arivo_ports=$challenge_port;fi
    if [ "$ui_state" = missing ];then arivo_ports="${arivo_ports:+$arivo_ports и }$port";fi
    [ -n "$arivo_ports" ] || return 0
    if [ -t 0 ];then
        printf 'Разрешить в UFW TCP %s на %s с любых адресов? Вход в панель откроется после проверки HTTPS. [y/N] ' "$arivo_ports" "$address"
        IFS= read -r arivo_yes || arivo_yes=''
        case "$arivo_yes" in y|Y|yes|YES|Yes|да|Да|ДА) ;; *)return 1;; esac
    else
        echo 'Нет интерактивного терминала. Arivo не меняет UFW без согласия.'
        return 1
    fi
    if [ "$acme_state" = missing ];then
        arivo_ufw_add acme "$challenge_port" || return 1
        arivo_new_acme=yes
    fi
    if [ "$ui_state" = missing ];then arivo_open_https=yes;fi
    return 0
}

arivo_ufw_rollback() {
    if [ -n "$arivo_new_https" ];then arivo_ufw_remove https || echo 'Проверьте правило HTTPS в UFW' >&2;fi
    if [ -n "$arivo_new_acme" ];then arivo_ufw_remove acme || echo 'Проверьте правило ACME в UFW' >&2;fi
    arivo_new_acme=''
    arivo_new_https=''
    arivo_open_https=''
}

# The executor derives these ports from committed, active Caddy routes. The
# arguments are never a command, a domain name, or a user-supplied rule.
arivo_ufw_routes() {
    address=$1
    arivo_mode=$2
    shift 2
    if ! command -v ufw >/dev/null 2>&1; then echo inactive; return; fi
    arivo_ufw_status=$(LC_ALL=C ufw status verbose) || return 1
    if ! printf '%s\n' "$arivo_ufw_status" | grep -q '^Status: active$'; then echo inactive; return; fi
    if printf '%s\n' "$arivo_ufw_status" | grep -q '^Default: allow (incoming)'; then echo permissive; return; fi
    arivo_changed=''
    for arivo_tcp in "$@"; do
        arivo_state=$(arivo_ufw_needed "$arivo_tcp") || return 1
        if [ "$arivo_mode" = apply ]; then
            if [ "$arivo_state" != missing ] || ! arivo_ufw_add "route-$arivo_tcp" "$arivo_tcp" >/dev/null; then
                for arivo_previous in $arivo_changed; do arivo_ufw_remove "route-$arivo_previous" >/dev/null || true; done
                return 1
            fi
            arivo_changed="$arivo_changed $arivo_tcp"
            arivo_state=added
        fi
        printf '%s %s\n' "$arivo_tcp" "$arivo_state"
    done
}

arivo_ufw_prune() {
    # Keep shared HTTP(S) while at least one route still uses the listener.
    for arivo_file in "$arivo_firewall_dir"/ufw-route-*; do
        [ -f "$arivo_file" ] || continue
        arivo_number=${arivo_file##*-}
        case "$arivo_number" in *[!0-9]*|'') continue;; esac
        case " $* " in *" $arivo_number "*) continue;; esac
        arivo_ufw_remove "route-$arivo_number" || return 1
    done
}
