#!/usr/bin/env bash
# The final LLVM report reads the original ELF. Only installed test copies
# omit the non-loaded mapping sections. Keep every live profile counter.
set -euo pipefail
binary=$(realpath "$1")
dest=$2
[[ $binary != "$(realpath -m "$dest")" ]]
strip --strip-unneeded --remove-section=__llvm_covmap --remove-section=__llvm_covfun \
    -o "$dest" "$binary"

# Reading a missing section may only print a warning, so check sizes first.
for file in "$binary" "$dest"; do
    size -A "$file" | awk '
        $1 ~ /^__llvm_prf_(names|cnts|data)$/ && $2>0 { n++ }
        END {if(n!=3) exit 1}' || { echo "Missing LLVM runtime counters" >&2; exit 1; }
done
profile_digest() {
    LC_ALL=C readelf -W -x __llvm_prf_cnts -x __llvm_prf_names -x __llvm_prf_data "$1" | sha256sum
}
before=$(profile_digest "$binary")
after=$(profile_digest "$dest")
[[ $before == "$after" ]] || { echo 'LLVM runtime sections changed during preparation' >&2; exit 1; }
bytes=$(stat -c %s "$dest")
echo "Instrumented installation copy: $bytes / 67108864 bytes"
if (( bytes > 67108864 )); then
    echo 'Instrumented copy exceeds the installer limit' >&2
    exit 1
fi
chmod 0755 "$dest"
