# Device provider v1 · 设备接入

参阅 [设备接入与验收](DEVICE-PORT.md) 了解可选电池接口、QModem、双频合一、拓扑图片替换与一键离线验证。

[Method index](API.md) · [AI](../AGENTS.md) · [Signaling](SIGNALING.md) · [Transport code](../core/provider.rs)

Choose one RPC with `python3 tools/catalog.py signaling_status`. Add its name to [adapters/provider.json](../adapters/provider.json), implement the method in a local service and rebuild with [stage.py](PORTING.md). No changes to the web dispatcher are needed for an existing method. To start with read-only signaling, use this entire manifest.

```json
{"methods":["signaling_status","signaling_packets"]}
```

每个外接方法都需由设备方提供实现。编译时会将清单嵌入程序，并同时生成 rpcd 的 ACL 和网页可用方法列表。默认 `{}` 仅启用 OpenWrt 内置适配器。可按需替换其中五个业务读取方法。`capabilities` 和 `logout` 始终由核心管理。不要把所有示例一次性启用在生产设备上。

| Manifest key | Meaning |
|---|---|
| methods | Exact Sios RPC names. The service takes precedence over the built-in reader. An unavailable service returns an error. |
| bands | For externally provided wireless data, list the available bands, e.g. `["2g","5g"]`. |
| kinds | Allowed configuration operations. Require both `config_submit` and `config_status`. See [payload examples](../api/config.json). |
| features | Additional UI flags from [API](API.md). Enable each CGI only after separate deployment and authorization. |

## Local protocol

Bind a Unix stream socket at `/var/run/sios/provider.sock` on the device. Only the trusted service and rpcd should have access. Protect the parent directory against replacement, verify local peer credentials, and keep the listener off TCP. An alternative path can be supplied at **build time** via `SIOS_PROVIDER_SOCKET`. Do not expose that setting to browser input.

One request and one response per connection, UTF-8 JSON terminated by LF. The backend checks the registered schema, session and RPC permission before connecting. Read and write timeouts are four seconds each. Return a receipt for long jobs. Keep a response within 2 MiB including LF and respect any lower transport limit on the target. Short pages are preferred.

```json
{"api":1,"method":"signaling_status","args":{},"owner":"<64 hex characters>","grants":[]}
```

```json
{"ok":true,"data":{"active":false,"count":0,"generation":"sample-1"}}
```

```json
{"ok":false,"error":{"code":"busy","message":"设备正在处理上一项请求。"}}
```

`owner` is a per-session digest for isolating jobs and records. It is not a credential. Do not log it, persist it unnecessarily or accept it from an HTTP client. `grants` lists allowed related reads for `overview` (wireless, wired, cellular, client_access, hardware_status). Omit restricted details if the corresponding grant is absent. Power writes require hardware_status. For panel_control.lock_schedule_save the service receives cellular and panel_read grants. Check the [working provider exercise](ADAPTER-REGRESSION.md) for the manifest, job format and readback tests. Validate required fields, nested payloads, device state and ownership in the service. Return only safe error text. Allowed adapter error codes are invalid_input, unsupported, forbidden, conflict, busy, incorrect, permission, unconfirmed, not_found, verification and unavailable. Unknown codes map to unavailable. See the [field rules](../api/rules.json) and [workflow tests](DEVELOPERS.md).

接口检索结果中的 `compiled` 对应默认构建。`sios list` 查看自己的注册清单，登录后调用 `capabilities` 查看当前会话能力。外部服务暂时离线时已注册的方法仍存在，页面可提示暂不可用。设备服务负责硬件探测及写入后的回读。涉及配置请先检查任务归属、修订号和回滚能力。短信、密钥、原始日志及鉴权信息不要写入诊断日志。

## Verify without hardware

Run `python3 tools/check-provider.py` from the root. It compiles an isolated all-method build in a temporary directory, replaces ubus with a test double, starts a local socket and checks the examples and negative cases. The service returns fixtures. The suite also checks selected in-memory workflows. It does not run a real device service. Test hardware, UI workflows and data correctness separately. Use `python3 tools/check.py` with the stock manifest before changing the target profile.
