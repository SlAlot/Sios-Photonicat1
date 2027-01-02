#!/usr/bin/env bash
# Offline assembly from the verified release and the owner's local sources.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
if ! command -v cargo >/dev/null && [[ -f "$HOME/.cargo/env" ]]; then source "$HOME/.cargo/env"; fi
export SIOS_ENGINE="${SIOS_ENGINE:-$root/engine}"
export QMODEM_CM_SRC="${QMODEM_CM_SRC:-$root/qmodem/quectel_CM_5G_M/src}"
python3 -B tools/check-swrt-inputs.py
export PYTHONDONTWRITEBYTECODE=1
platform=$(realpath "${SWRT_PLATFORM:?Build tools/swrt-platform/build.sh first}")
test -s "$platform/kernel.img"
grep -q "  services-root/lib/modules/6.12.112/ath11k.ko$" "$platform/photonicat-host.sha256" || { echo "Rebuild SWRT_PLATFORM with wireless region support"; exit 1; }
(cd "$platform" && sha256sum -c photonicat-host.sha256)
# Reject cached FITs built before the board model update.
python3 - "$platform/kernel.img" <<'PYFIT'
import sys
from pathlib import Path
if b'Photonicat-1\0' not in Path(sys.argv[1]).read_bytes():
    sys.exit("Rebuild SWRT_PLATFORM with tools/swrt-platform/build.sh (Photonicat-1 DTB required)")
PYFIT
if [[ -n "${SIOS_CLIENT_ROOT:-}" ]]; then
    SIOS_CLIENT_ROOT=$(realpath -e "$SIOS_CLIENT_ROOT")
    export SIOS_CLIENT_ROOT
fi
engine=$(realpath "$SIOS_ENGINE")
export SIOS_ENGINE="$engine"
export STAGING_DIR="$(realpath "$STAGING_DIR")"
target=aarch64-unknown-linux-musl
fwtool="$STAGING_DIR/host/bin/fwtool"
fs=$SWRT_FS
[[ $fs == ext4 || $fs == squashfs ]] || exit 1
cm_src=$(realpath "$QMODEM_CM_SRC")
version=$(python3 -B adapters/swrt/swrt_inputs.py)
base="${SWRT_BASE_DIR:-$root/out/swrt-base}/immortalwrt-photonicat-1-$fs-sysupgrade-2.3.img.gz"
out="$root/out/${1:-Sios-$version-Photonicat1-$fs-sysupgrade.img.gz}"
[[ "$out" == *.img.gz && ! -e "$out" && ! -e "$out.sha256" ]] || { echo 'Choose a new .img.gz name' >&2; exit 1; }
[[ -x "$fwtool" && -f "$engine/src/main.rs" && -f "$base" ]] || { echo 'Check firmware, fwtool and engine paths in docs/SWRT.md' >&2; exit 1; }
for bin in "$STAGING_DIR"/toolchain-*/bin; do
    if [[ -x "$bin/aarch64-openwrt-linux-musl-gcc" ]]; then export PATH="$bin:$PATH"; break; fi
done
export CC_aarch64_unknown_linux_musl=aarch64-openwrt-linux-musl-gcc
export AR_aarch64_unknown_linux_musl=aarch64-openwrt-linux-musl-ar
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
export CARGO_NET_OFFLINE=true
unset CARGO_TARGET_DIR PYTHONOPTIMIZE
command -v "$CC_aarch64_unknown_linux_musl"
work=$(mktemp -d "$HOME/sios-swrt.XXXXXXXX")
echo "Build directory $work"
rsync -aR --exclude=target --exclude=__pycache__ adapters core api web router tools docs companion Cargo.toml Cargo.lock "$work/"
cd "$work"
"$fwtool" -i meta.json "$base"
cargo build --locked
cargo test --locked
python3 tools/check.py
python3 tools/check-provider.py
cargo test --locked --features swrt
python3 tools/check-swrt.py
python3 tools/check-swrt-network.py
python3 tools/check-swrt-services.py
cargo test --locked --manifest-path companion/backend/Cargo.toml
cargo build --locked --manifest-path companion/backend/Cargo.toml --release --target "$target" --features pushplus-https --bin wlmb-server
python3 tools/stage.py --swrt "$target" stage
python3 tools/check-profile.py stage --target "$target"
python3 adapters/swrt/build-engine.py "$engine" "$work/engine" "$work/additions" "$work/meta.json"
python3 -B adapters/swrt/build-cm.py "$cm_src" "$work/cm-src" "$work/cm-bin"
python3 adapters/swrt/image.py --cm "$work/cm-bin" --platform "$platform" --base "$base" --stage stage --engine "$engine" \
    --engine-bin additions/usr/libexec/sios-engine --panel "companion/backend/target/$target/release/wlmb-server" \
    --fwtool "$fwtool" --output "$out"
