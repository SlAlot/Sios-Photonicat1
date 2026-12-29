# Sios · Network Panel

**English** · [简体中文](README.zh-CN.md) · [Port with AI](AGENTS.md) · [AI checklist and prompt](docs/AI-PORT.md) · [API v1](docs/API.md) · [Review checklist](docs/REVIEW.md) · [Device integration and checks](docs/DEVICE-PORT.md) · [Photonicat 1 adapter](docs/SWRT.md)

Manage an OpenWrt router from a phone or desktop. Sios brings cellular reception, Wi-Fi, connected devices and traffic into one local dashboard. The screenshots show the generic interface with simulated readings. The current UI is in Chinese.

| Desktop · light | Mobile · dark |
|:--|:--|
| [![Sios desktop overview](docs/screenshots/desktop.png)](docs/screenshots/desktop.png) | [![Sios mobile overview](docs/screenshots/mobile.png)](docs/screenshots/mobile.png) |

[Developer guide](docs/DEVELOPERS.md) · [AI porting workflow](AGENTS.md) · [Companion coverage](companion/README.md)

Try the UI on your computer with `python3 tools/demo.py` and open [localhost](http://127.0.0.1:8099/). Sign in as root with a blank password. All readings and changes are simulated. Never enter real credentials.

**[27 companion routes](companion/README.md)** · [Device integration and verification](docs/DEVELOPERS.md). Enable only operations that the target can apply and read back.

## What you can reuse

- **One view of your connection.** Compare radio quality, active bands, network ports, live rates and usage before changing settings.
- **A local management UI.** Static assets run on the router. The browser uses OpenWrt sessions and per-method permissions. No Node.js runtime on the device.
- **Feature-by-feature porting.** Start with read-only system data. Add Wi-Fi, SMS or diagnostics independently using the [API catalog](api/v1.jsonl). Unsupported features can stay hidden.
- **WeChat companion.** With the [optional service](companion/) and cellular adapter running, open **网络面板** on the management LAN. Choose **OpenWrt**, enter `<LAN-IP>:1117` and sign in with the router administrator account.

[Connect a local device service](docs/PROVIDER.md) · [Signaling extension](docs/SIGNALING.md). Bring your own decoder to display signaling records. Capture and decoding are outside this repository.

## Choose a starting point

| Goal | Entry |
|---|---|
| Port to a new device | [OpenWrt quick start](docs/PORTING.md) · [Minimal adapter](adapters/openwrt/mod.rs) |
| Ask an AI agent to implement one feature | [Start here](AGENTS.md) · `python3 tools/catalog.py wifi_power` |
| Trace an adapter | [Example](adapters/example/mod.rs) · [UI](web/) · [Dispatcher](core/main.rs) |

Give Sios the main LAN web address. **Keep LuCI on port 8080 by default** for recovery and plugin management. A LuCI-free image is optional after auditing dependencies. The generic starter exposes overview, identity, time, wireless and WAN status, capability discovery and logout. Board functions require an adapter. This checkout contains no private signaling decoder or signing credentials.

For personal study, non-commercial modification and self-compilation. See [Sios terms](NOTICE-SIOS.md), [Network Panel terms](companion/LICENSE) and individual third-party licenses before distribution.
