#!/usr/bin/env bash
# Build on the Linux filesystem. Use the pinned archives from SHA256SUMS.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export sw=$(realpath "${1:?SWRT firmware source directory}")
archives=$(realpath "${2:?source archives directory}")
work=$(realpath -m "${3:?new output directory}")
export STAGING_DIR="$(realpath -e "${STAGING_DIR:?Set STAGING_DIR as described in docs/SWRT.md}")"
test -f "$sw/.config" && test -f "$sw/scripts/patch-board-power.py" || { echo 'Check SWRT_FIRMWARE in docs/SWRT.md' >&2; exit 1; }
mkdir "$work"
cd "$work"
cp "$here"/* .
while read -r digest file; do ln -s "$archives/$file" "$file"; done <SHA256SUMS
sha256sum -c SHA256SUMS
for dir in src packages; do
    mkdir "$dir"
    name=$dir
    if [[ $dir == src ]]; then name=source; fi
    tar xf "$name.tar.gz" --strip-components=1 -C "$dir"
done
for archive in iputils-*.tar.gz wireguard-*.tar.xz iproute*.tar.xz miniupnpd-*.tar.gz libcap-ng-*.tar.gz sqm-*.tar.zst; do tar xf "$archive"; done
for step in prep kmake wireless services package-kernel; do bash "$step"; done
