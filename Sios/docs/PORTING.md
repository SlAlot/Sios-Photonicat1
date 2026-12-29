# OpenWrt port · 部署与回退

参阅 [设备接入与验收](DEVICE-PORT.md) 了解可选电池接口、QModem、双频合一、拓扑图片替换与一键离线验证。

[Developer guide · 开发与验收](DEVELOPERS.md) · [Home](../README.md) · [接口](API.md) · [AI](../AGENTS.md)

### 1. Build without touching a router

Use Linux, current stable Rust with edition 2024 (1.88 or newer for the companion), Python 3.10+, a C toolchain and libcrypt development files for the GNU host. Install the musl target matching the router. First build needs access to Cargo dependencies. The example is ARM64. Other targets may require the matching SDK linker.

```sh
# Debian / Ubuntu host with rustup installed
sudo apt-get install build-essential libcrypt-dev python3 python3-venv jq
[ ! -f "$HOME/.cargo/env" ] || . "$HOME/.cargo/env"
rustup target add aarch64-unknown-linux-musl
cargo build --locked
cargo test --locked
python3 tools/check.py
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
python3 tools/stage.py aarch64-unknown-linux-musl out/my-router
python3 tools/check-profile.py out/my-router
```

Run from the repo root using Cargo's normal target directory. Use a new output path. The stage contains `www-sios/`, `usr/libexec/rpcd/sios` and `usr/share/rpcd/acl.d/sios.json`. Include those in a test image with rpcd, ubus CLI, uhttpd and uhttpd-mod-ubus. Do not put the source tree or target directory in the web root. Staging never connects to your router.

The stock catalog describes a default checkout. After changing the adapter or provider manifest, use `python3 tools/check-profile.py out/my-router` to compare the staged roles, executable presence and UI methods with the host registration. Rebuild into a new directory after edits. Cross-compiled executables still need a target test. Keep the stock catalog unchanged during a port.

### 2. Port one capability

Start with [OpenWrt](../adapters/openwrt/mod.rs). To keep your board separate, copy that module into adapters/myboard and select it in [core/main.rs](../core/main.rs). The [test adapter](../adapters/example/mod.rs) demonstrates a single band without hardware. Check `python3 tools/catalog.py wireless`. Add methods to METHODS, discover them only when present and authorized, then implement handle. Rebuild the binary, ACL and pages together. Follow the [AI checklist](../AGENTS.md) for negative tests.

### 3. Keep LuCI on 8080 / 默认保留救援入口

默认把原 LuCI 的 HTTP 监听迁至 **LAN:8080**，Sios 使用 **LAN:80**。仅在隔离测试机实施。先记录实际 LAN 地址、所有 IPv4/IPv6 监听、登录方式、HTTPS 跳转、反代与防火墙。保持 SSH 或串口可用，备份 uhttpd、rpcd、ACL 和原网页目录。端口被占用时先解决冲突。不要对供网机直接套用模板。

- Merge the [example](../adapters/openwrt/uhttpd.example) into the existing uhttpd config, using the actual LAN address. Keep LuCI's existing home, handlers and TLS settings. First add 8080 alongside the old listener, reload on the test device and verify login there. Check for an HTTPS redirect that changes the intended port. Preserve a working secure management path. Use trusted LAN or a TLS reverse proxy, never expose HTTP credentials to WAN.
- Once recovery works, release port 80 from the old site on **both** address families. Serve /www-sios on the management LAN with /ubus. Keep rpcd authentication and scoped ACLs. Reload rpcd and uhttpd after installation in a maintenance window. Verify `ubus -v list sios`, sign in at the LAN address, check the UI and test LuCI at `http://<LAN-IP>:8080/cgi-bin/luci/` again. Verify no WAN or guest access, including IPv6.
- Roll back by restoring the saved web root, ACLs, binary and service configs through the independent recovery session. Remove only the newly added site and reload those services. Verify original login before closing SSH.
- **Optional LuCI-free image** — retain rpcd, ubus, authentication, uhttpd and an independent recovery path. Remove LuCI links from the UI and disable plugin frames that depend on it. Audit package dependencies first. The generic build does not uninstall anything.

### 4. Browser preview

`python3 tools/screenshots.py` renders the generic dashboard with local synthetic data using Python Playwright, Chromium and Chinese fonts (or set SIOS_BROWSER=msedge). It writes docs/screenshots. The demo never logs in to a real device. Test your own adapter with actual hardware before enabling writes.

## Optional companion build · 可选小程序服务

```sh
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
cargo build --locked --release --target aarch64-unknown-linux-musl --manifest-path companion/backend/Cargo.toml --bin sios-panel
```

The binary is `companion/backend/target/aarch64-unknown-linux-musl/release/sios-panel` with Cargo's default output path. Stage it separately. [Check session grants, persistent storage and LAN access](../companion/README.md).
