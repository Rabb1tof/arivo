#!/bin/sh
# No network or privileges: emulate UFW status and the receipt format. A
# disposable guest separately checks the actual INPUT chain and connectivity.
set -eu
fixture=$(mktemp -d)
trap 'rm -f -- "$fixture"/ufw-* "$fixture/log" "$fixture/rules.sh"; rmdir "$fixture"' EXIT
python3 -I -B tools/installer_catalog.py ufw >"$fixture/rules.sh"
. "$fixture/rules.sh"
arivo_firewall_dir=$fixture
address=192.0.2.7
base='Status: active
Default: deny (incoming), allow (outgoing), deny (routed)
22/tcp                     ALLOW IN    Anywhere
22/tcp (v6)                ALLOW IN    Anywhere (v6)'
arivo_ufw_status="$base
80/tcp ALLOW IN Anywhere
443/tcp ALLOW IN 192.0.2.9
1100:1200/tcp DENY IN Anywhere
3000,3005/tcp ALLOW IN Anywhere
8080/udp ALLOW IN Anywhere
18080/tcp (v6) ALLOW IN Anywhere (v6)"
[ "$(arivo_ufw_needed 80)" = existing ]
[ "$(arivo_ufw_needed 443)" = restricted ]
[ "$(arivo_ufw_needed 1138)" = restricted ]
[ "$(arivo_ufw_needed 3005)" = existing ]
[ "$(arivo_ufw_needed 8080)" = missing ]
[ "$(arivo_ufw_needed 18080)" = missing ]
arivo_ufw_status="$base
192.0.2.7 80/tcp       ALLOW IN   Anywhere # ACME
192.0.2.7 443/tcp      LIMIT IN   Anywhere"
[ "$(arivo_ufw_needed 80)" = existing ]
[ "$(arivo_ufw_needed 443)" = restricted ]
arivo_ufw_status="$base
Nginx Full ALLOW IN Anywhere"
[ "$(arivo_ufw_needed 80)" = custom ]
echo "ok  ufw_does_not_expand_custom_or_limited_rules"

# Always intercept every invocation. Changes are recorded only in this test directory.
mock_status=$base
mock_rule=''
log=$arivo_firewall_dir/log
: >"$log"
ufw() {
    case "$1 $2" in
        'status verbose') printf '%s\n' "$mock_status" ;;
        'show added') printf '%s\n' "$mock_rule" ;;
        'allow proto')
            printf '%s\n' "$*" >>"$log"
            [ "$9" != 19090 ] || return 1
            mock_rule="ufw allow to $7 port $9 proto tcp comment '${11}'" ;;
        '--force delete') printf '%s\n' "$*" >>"$log"; mock_rule='' ;;
        *) exit 99;;
    esac
}
challenge_port=80
port=8731
if arivo_ufw_offer </dev/null; then exit 1;fi
[ ! -s "$log" ]
mock_status='Status: inactive'
[ "$(arivo_ufw_routes "$address" inspect 80 443)" = inactive ]
mock_status="$base
80/tcp ALLOW IN Anywhere"
[ "$(arivo_ufw_routes "$address" inspect 80 443)" = '80 existing
443 missing' ]
[ ! -s "$log" ]
arivo_ufw_routes "$address" apply 443
arivo_ufw_prune 443 8080
[ -f "$arivo_firewall_dir/ufw-route-443" ] && [ "$(wc -l <"$log")" -eq 1 ]
arivo_ufw_prune 8080
[ ! -e "$arivo_firewall_dir/ufw-route-443" ]
grep -Fq -- '--force delete allow proto tcp from 0.0.0.0/0 to 192.0.2.7 port 443' "$log"
arivo_ufw_routes "$address" apply 18080
mock_rule="ufw allow to $address port 18080 proto tcp comment 'renamed-by-owner'"
arivo_ufw_prune
[ "$(wc -l <"$log")" -eq 3 ]
echo 'ok  ufw_requires_consent_and_revokes_only_unchanged_rules'
if arivo_ufw_routes "$address" apply 443 19090;then exit 1;fi
[ ! -e "$arivo_firewall_dir/ufw-route-443" ] && [ ! -e "$arivo_firewall_dir/ufw-route-19090" ]
[ "$(wc -l <"$log")" -eq 6 ]
echo 'ok  ufw_partial_failure_undoes_only_this_request'
