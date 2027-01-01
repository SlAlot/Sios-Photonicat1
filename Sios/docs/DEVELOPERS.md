# Sios developer guide · 开发者入门

首次接入多 WAN 计量或定时锁定时，按[最小适配演练](ADAPTER-REGRESSION.md)运行 `python3 tools/check-adapter-lab.py out/adapter-lab`，分别记录模拟 RPC、页面和真机证据。

[Optional provider contracts and regression tests · 可选接口与跨设备回归](ADAPTER-REGRESSION.md)

[English home](../README.md) · [中文首页](../README.zh-CN.md) · [AI](../AGENTS.md) · [API](API.md) · [Deployment](PORTING.md)

## First build · 第一次编译

Use a stock checkout on Linux or the Linux filesystem inside WSL. Follow [build prerequisites and staging](PORTING.md) first. Run commands from the directory containing Cargo.toml. The optional preview works without Rust. Build the companion separately if you need WeChat.

```sh
rustup target add aarch64-unknown-linux-musl
cargo build --locked
cargo test --locked
python3 tools/check.py
python3 tools/check-provider.py
python3 tools/try-port.py wireless
python3 tools/try-port.py ddns
```

The two examples compile both a host binary and an ARM64 overlay in a temporary directory and discard them on exit. The native wireless fixture verifies a single 5 GHz band, overview consistency and rejection of unauthorized reads and writes. The DDNS example uses the real dispatcher and a local Unix socket with simulated ubus and provider responses. It never updates an external DNS record. Expect a line ending in `passed` from each example.

先用默认源码执行上面两条适配示例。演示不会改动工作目录的清单，也不会连接设备。要保留自己的构建产物，按下方示例修改目标清单后运行 stage.py 和 check-profile.py。示例使用 ARM64，其他架构需传入 `--target` 并配置对应链接器。

## Preview · 本地预览

Run from the repository root with Python 3.10+. Use `python` on Windows. No router or Rust toolchain is required for the demo.

```sh
python3 tools/demo.py
```

Open http://127.0.0.1:8099/ and sign in as root with an empty password. Stop with Ctrl+C to discard changes. Restart with `--readonly` to inspect restricted controls or `--port 8100` to change ports. The demo accepts dummy credentials. Keep it on loopback and never deploy it.

在项目根目录启动，使用 root 空密码。请勿输入真实账号、短信、密钥或令牌。重启模拟服务即可清空状态。演示网页直接使用模拟接口，真实 rpcd 和设备服务需要另测。

| Layer · 层 | What to check · 验证范围 |
|---|---|
| UI | Desktop and mobile navigation, missing permissions, initial setup and errors · 双端导航、权限、引导、异常提示 |
| In-memory state | DDNS task recovery, scheduled reboot settings, SMS outbox/deletion and forwarding preferences · 可回读示例，绝不重启或投递短信 |
| Fixtures | Other operations may return fixed replies · 其他接口可能只返回示例，不能据此认定写入成功 |
| Target only | Drivers, actual authentication, forwarding, packages, OTA and companion · 真机驱动、鉴权、转发、软件安装、更新与小程序需另验 |

## Port one feature · 以 DDNS 为例

```sh
python3 tools/catalog.py --exact ddns
python3 tools/catalog.py --exact config_submit/ddns
python3 tools/catalog.py --exact config_submit
python3 tools/catalog.py --exact config_status
```

1. Read `args`, `rules` and the named UI reader. Check units, optional fields and unknown values. `compiled` describes the stock profile. The catalog has 91 RPCs, 32 configuration kinds, 5 CGI contracts and 27 companion routes. A kind is carried by config_submit. Only seven RPCs are registered by default.
2. Start with the read method in [provider.json](../adapters/provider.json). Implement the [local provider](PROVIDER.md). Check the generated ACL, `sios list` and a restricted login. Hide unsupported actions and reject unauthorized calls in the backend.
3. For writes add both task methods and the `ddns` kind. Validate the decoded payload against the target. Keep secrets out of responses and logs. Use the current revision and a fresh job ID. If the reply is lost, recover the same job. Re-read DDNS after apply and test rollback.
4. Connect [signaling](SIGNALING.md) separately if needed. Supply your own parser and authenticated export handler. Check [companion coverage](../companion/README.md) before advertising mobile features.

先跑下方默认构建检查，再按上面的四条命令查询。只读先接 ddns。需要写入时，在清单合并以下字段，并保留已有方法和配置类型。

```json
{"methods":["ddns","config_submit","config_status"],"kinds":["ddns"]}
```

[DDNS 示例清单](../adapters/example/ddns.json)可用于全新副本。已有清单请合并字段，避免覆盖原有功能。先按[本地服务协议](PROVIDER.md)实现目标端的 Unix 套接字服务。只写清单不会启动该服务。

```sh
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
python3 tools/stage.py aarch64-unknown-linux-musl out/ddns
python3 tools/check-profile.py out/ddns
```

清单只声明能力。设备服务要校验参数、权限、任务归属和修订号。提交后刷新页面，确认原任务可恢复。用第二个会话验证无法读取前一会话的任务。再用旧修订号提交，应返回冲突。回读时核对实际设置，不能回显密钥。

## Checks · 验收

On Linux install the [build prerequisites](PORTING.md). Run the stock checks before changing the manifest. Browser tests start their own loopback server. Use an isolated Python environment for Playwright.

```sh
cargo build --locked
cargo test --locked
python3 tools/check.py
python3 tools/check-provider.py
cargo test --locked --manifest-path companion/backend/Cargo.toml
python3 -m venv .venv
. .venv/bin/activate
python3 -m pip install playwright
python3 -m playwright install chromium
python3 tools/check-ui.py
```

After editing contracts, run `cargo build --locked` and `python3 tools/catalog.py --generate` on the stock profile, review the diff and run `python3 tools/catalog.py --check`. For a custom manifest use [stage.py](../tools/stage.py) with a fresh output directory. It compares method names across registration, ACL and HTML. Verify role permissions separately.

Ubuntu 如提示 ensurepip 不可用，安装与当前解释器匹配的 python3-venv 后重新创建环境。浏览器测试也可单独在 Windows 运行。Windows 已安装 Edge 时可在 PowerShell 设置 `$env:SIOS_BROWSER="msedge"`，安装 Playwright 后运行 `python tools/check-ui.py`。浏览器用例覆盖桌面和手机视口。真实手机键盘、微信小程序、硬件和断电恢复仍需现场验收。

遇到页面隐藏，依次核对构建清单、会话能力、设备读数。遇到 unavailable，检查本地服务与套接字。遇到 conflict，重新读取最新状态再决定是否提交。不要自动重放写操作。

Deploy Sios on the LAN management address. Keep LuCI on LAN port **8080** by default and verify recovery access first. 仅在明确要求且确认依赖与备用入口后移除 LuCI。公开前按[审核清单](REVIEW.md)复核。

## Companion example · 小程序接入示例

See [SMS persistence and process restart tests](../companion/README.md) before enabling SMS. Start with the [27-route matrix](../companion/README.md). Build the optional service separately. Provide a stable modem ID and enable only verified features in overview.panel. The browser and mini program share device operations but use different sessions.

```sh
python3 tools/catalog.py --exact wlmb/api/network_mode_prepare
python3 tools/catalog.py --exact panel_read
python3 tools/catalog.py --exact panel_control
cargo test --locked --manifest-path companion/backend/Cargo.toml --bin sios-panel
```

以网络模式切换为例，设备在 overview.panel 声明 networkMode。登录后检查 capabilities.networkMode。调用 network_mode_status 并查询任务，读取设备返回的 options 和 revision。让用户选择 mode，连同 modem、revision 提交 network_mode_prepare。查询任务后展示确认信息，用户确认后原样携带 mode、modem、revision 和 confirmation 调用 network_mode_execute。查询执行任务并重新读取模式。版本冲突时清空旧确认并刷新。禁止以任务入队代替成功。

## Reference comparison · 完整版核对

`python3 tools/check-reference.py /path/to/reference.jsonl /path/to/www-sios` reads a local index and web tree. It compares method names, existing field types, permissions, navigation, nested operations and CGI names. Keep reference sources outside this repository. The check cannot verify runtime behavior.

对照 Air6 1.1.5 完整版时，原有 82 个主 RPC、29 种配置、2 个板级硬件入口、4 个原清单 CGI 和 14 个原小程序入口均有映射。发布版网页另有信令导出 CGI。硬件改用 hardware_status 和 hardware_save，写入保留 section，其余字段随对象序列化到 payload。USB、面板灯、按键和磁盘保活需要目标设备自行实现。信令使用 [独立接口](SIGNALING.md)，只接收适配者提供的数据。LuCI 使用独立管理入口。通用版不打包这些私有服务或原厂解析算法。
