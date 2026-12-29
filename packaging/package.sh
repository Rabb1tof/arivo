#!/bin/sh
# Usage: sh packaging/package.sh path/to/arivo /private/release-ed25519.pem dist [channel]
set -eu
umask 077
bin=$(realpath "$1")
key=$(realpath "$2")
out=$3
channel=${4:-https://github.com/Rabb1tof/arivo/releases/latest/download}
# Pin the three downloads to one release while leaving the update channel on latest.
payload=${ARIVO_PAYLOAD_BASE:-$channel}
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
for base in "$channel" "$payload"; do
    case "$base" in
        https://*|file:///*) ;;
        *) echo "Use a public HTTPS channel or a local directory." >&2; exit 1;;
    esac
    case "$base" in *[!A-Za-z0-9._:/-]*) echo 'Invalid release channel' >&2; exit 1;; esac
done
version=${ARIVO_VERSION:-}
if [ -z "$version" ]; then version=$("$bin" --version | awk '$1=="arivo"{print $2}'); fi
printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([-+][A-Za-z0-9.-]+)?$'
arch=${ARIVO_ARCH:-$(uname -m)}
case "$arch" in x86_64|aarch64) ;; *) echo 'Unsupported architecture' >&2;exit 1;; esac
mkdir -p "$out"
cd "$out"
stem="arivo-linux-$arch"
bytes=$(wc -c <"$bin" | tr -d ' ')
sha=$(sha256sum "$bin" | cut -d' ' -f1)
gzip -n -9 -c "$bin" > "$stem.gz"
archive_sha=$(sha256sum "$stem.gz" | cut -d' ' -f1)
printf '{"arch":"%s","version":"%s","bytes":%s,"sha256":"%s","archive_sha256":"%s"}\n' "$arch" "$version" "$bytes" "$sha" "$archive_sha" > "$stem.json"
openssl pkeyutl -sign -inkey "$key" -rawin -in "$stem.json" -out "$stem.sig"
openssl pkey -in "$key" -pubout -out release.pub
openssl pkeyutl -verify -pubin -inkey release.pub -rawin -in "$stem.json" -sigfile "$stem.sig"
for operation in install uninstall; do
{
    printf '#!/bin/sh\nset -eu\numask 077\nchannel="%s"\n' "$channel"
    printf 'payload="%s"\n' "$payload"
    printf 'key="%s"\n' "$(base64 -w0 release.pub)"
    printf 'operation="%s"\n' "$operation"
    cat "$here/bootstrap.sh.in"
} > "$operation.sh"
chmod 0755 "$operation.sh"
done
# A detached changelog keeps the manifest readable by older updaters.
cp "$here/../CHANGELOG.md" CHANGELOG.md
openssl pkeyutl -sign -inkey "$key" -rawin -in CHANGELOG.md -out CHANGELOG.sig
openssl pkeyutl -verify -pubin -inkey release.pub -rawin -in CHANGELOG.md -sigfile CHANGELOG.sig
sha256sum install.sh uninstall.sh release.pub CHANGELOG.md CHANGELOG.sig arivo-linux-*.json arivo-linux-*.sig arivo-linux-*.gz > SHA256SUMS
printf 'Packaged version %s (%s). Confirm the public key fingerprint before publishing.\n' "$version" "$arch"
sha256sum release.pub
if [ "$channel" != "${channel#https://}" ]; then
    # The pinned digest belongs on a trusted download page outside the code it verifies.
    for role in panel agent; do
        printf '(f=$(mktemp) && trap '\''rm -f -- "$f"'\'' EXIT && curl -qfsSL --proto "=https" --proto-redir "=https" "%s/install.sh" -o "$f" && printf "%%s  %%s\\n" "%s" "$f" | sha256sum -c --status - && sh "$f" %s)\n' "$payload" "$(sha256sum install.sh | cut -d' ' -f1)" "$role" > "install-$role.txt"
    done
fi
