# Sios API v1 · 适配接口

[定时锁定 payload、OTA 身份字段和多 WAN 计量](ADAPTER-REGRESSION.md)

参阅 [设备接入与验收](DEVICE-PORT.md) 了解可选电池接口、QModem、双频合一、拓扑图片替换与一键离线验证。

[English home](../README.md) · [AI brief](../AGENTS.md) · [Wire index](../api/v1.jsonl) · [Mini program](../companion/docs/api-contract.json)

[External provider · 本地服务接入](PROVIDER.md) · [Signaling · 信令解析](SIGNALING.md)

## Find one feature / 先找功能

Run `python3 tools/catalog.py sms_` from the project root. It reads the checked-in JSONL offline. Each line represents a method, configuration kind or non-RPC endpoint. `args` lists argument types, not required fields or return types. `ui` is a literal search hint. `compiled` reports registration in the stock adapter. `request` and `data` are illustrative examples, not complete schemas. Check the dispatch guards and UI reader before choosing a response shape. No API key or external REST service is needed.

| 功能 | 读取入口 | 写入或动作 | 注意 |
|---|---|---|---|
| 登录与引导 | session.login, overview, setup_status, admin_info | setup_progress, admin_change, logout | 后台执行首次设置限制，不能只靠前端隐藏 |
| 首页和流量 | overview | 无 | [完整模拟返回](../tools/overview.json)，速率单位 B/s，用量单位 B |
| 有线与 LAN | wired, lan, network_mode | config_submit/wan, port, lan, dhcp_lease, binding, access_point | 接口名从目标设备获取 |
| 网络服务 | ipv6, dns, firewall, iptv, multicast, lan_vlan, upnp, ddns, wireguard | config_submit 下相应业务 | IPv6 分 ipv6_lan 和 ipv6_wan，静态 DNS 为 local_dns |
| 多线与中继 | multiwan, aggregation, repeater, repeater_scan | config_submit 下同名业务 | 扫描需要 radio |
| Wi-Fi | wireless, wifi_radios, wifi_power, guest | config_submit/wifi, wifi_radio, wifi_power, guest 和 wifi_share | 不要调用旧 wifi_save |
| 终端管理 | client_access, overview | client_alias_set, client_platform_set, config_submit/client_access | 不要把未读到的 MAC 映射为在线 |
| 硬件加速与队列 | flow_acceleration, hnat_qos, sqm | hnat_qos_save, config_submit/flow_acceleration, sqm | PPE 绑定不等于流量命中，未知用量返回缺失值 |
| USB、按键、灯 | hardware_status | hardware_save | section 与 JSON 字符串 payload。usb_tether、usb_output 可按需接入 |
| 蜂窝与流量限额 | modems, cellular, mobile_network_status | mobile_network_save, cellular_quota_save, modem_action, modem_at | 必须限制板型、权限和指令 |
| 锁频与小区 | panel_read | panel_control | lock_status, control_result 对应 lock_prepare, lock_execute。重启保持使用 keepAfterReboot 字段 |
| 信令解析 | signaling_status, signaling_packets | signaling_start, signaling_stop, signaling_clear, signaling_renegotiate | [记录与独立导出](SIGNALING.md)，设备方提供解析 |
| 短信与转发 | sms_list, sms_forward_settings | sms_send, sms_delete, sms_forward_configure | SIM 换卡、去重、不同收件箱独立测试，令牌不回显 |
| 系统维护 | diagnostics, system_log, system_time, device_identity, reboot_schedule | diagnostic_run, config_submit/timezone, reboot_schedule_save, service_power, system_reboot | 读取和执行分开授权 |
| 备份恢复 | backup_info | settings_backup_export, settings_backup_inspect, settings_backup_upload, config_submit/settings_restore | 先检查兼容性，再提交恢复任务 |
| 软件与插件 | packages_list, packages_status, plugins_list | packages_action, plugin_service | 上传与执行分开 |
| 更新 | ota_status, modem_flash_status | ota, modem_flash_action | 单独实现目标板校验、签名和回退，按目标设备选择分区 |
| 通知与 AI | notifications_status, agent_status | notifications_action, agent_action | agent_status 另查 agent_action 权限 |

## Wire format / 调用格式

Browser → same-origin `POST /ubus` with `Content-Type: application/json` → rpcd executable `/usr/libexec/rpcd/sios`. The browser gets a session via `session.login`. The zero session is for authentication only. Reuse [web/api.js](../web/api.js) to avoid putting credentials in logs or URLs.

```json
{"jsonrpc":"2.0","id":1,"method":"call","params":["<session>","sios","overview",{}]}
```

```json
{"jsonrpc":"2.0","id":1,"result":[0,{"ok":true,"data":{"board":{"model":"Example"},"system":{"uptime":7200}}}]}
```

```json
{"jsonrpc":"2.0","id":2,"result":[0,{"ok":false,"error":{"code":"unsupported","message":"设备不支持此功能。"}}]}
```

A nonzero ubus status, transport error and application error are distinct. Never retry a write because a reply timed out. rpcd inserts `ubus_rpc_session`. The adapter receives validated arguments, no token, and returns only the inner data. Incoming stdin is capped at 16 KiB, or 64 KiB for config_submit, settings_backup_inspect and settings_backup_upload. Individual methods must validate missing fields, ranges and nested JSON. Use null for missing readings. Do not invent values.

## Write contract / 配置写入

`config_submit/wifi` in the index means method `config_submit` with `kind="wifi"`. It is **not** a URL. Read the current revision, pass a fresh 32-hex task ID and JSON-encode payload exactly once. The reference UI calls:

```js
const task = await call('config_submit', {id, kind, revision, payload: JSON.stringify(changes)});
const current = await call('config_status', {id});
```

Trace [configuration.js](../web/configuration.js). Validate kind, payload, owner and revision on the server, serialize writes and verify readback. Bind each job ID to its authenticated owner inside the dispatcher before enabling async tasks. Keep tokens out of device commands. The stock adapter omits writes.

## Other transports

- Hardware uses `sios.hardware_status` and `sios.hardware_save` with the same envelope as other methods.
- `POST /cgi-bin/sios-{firmware,modem,package}-upload` takes a Bearer session and binary body. Modem joins Modem and DSP bytes and includes both lengths. `/cgi-bin/sios-plugin-view` creates a separate plugin session. See [api.js](../web/api.js). None of these CGI handlers ship in the generic overlay.
- WeChat uses LAN TCP 1117. See [companion](../companion/README.md) for authentication and feature discovery.

## Compatibility

The optional wan_save, wifi_save, port_set and modem_profile methods support legacy callers through the provider. Current pages submit the corresponding configuration kinds via config_submit. The device adapter implements writes explicitly. Hardware and signaling methods use the sios object and require translation for an older vendor-specific backend.


Add optional fields without changing existing types. For incompatible semantics introduce a separate method and retain the old reader. Regenerate v1.jsonl from the default Linux build, without optional Cargo flags. A registration is not proof of hardware support. Check ACLs, build flags, board guards and readback on the target.

## Discovery / 能力声明

`sios contract` lists all RPC fields. `sios list` lists methods compiled into this adapter. After login call `capabilities` before rendering menus. The server checks session access and hardware availability. Re-read after signing in again. The browser intersects the response with the staged method list.

```json
{"api":1,"methods":["overview","capabilities","logout","wireless"],"bands":["5g"],"features":[],"kinds":[]}
```

- `bands` uses 2g, 5g and 6g. `kinds` lists supported config_submit payloads. Both config_submit and config_status must be available for these writes.
- `features` may opt into clients, topology, usb, lights or buttons. The last three require hardware_status. Enable `battery` for optional power readings and `battery_policy` only with hardware_save and verified write support. See [battery fields and units](DEVICE-PORT.md#电池可选接口). Reserve integrated for a full settings implementation. Test the portable views first.
- Enable firmware_upload, modem_upload, package_upload or plugin_view only after deploying and independently authorizing the matching CGI. A feature flag never grants access.
- `session` means the session or its permission check failed. `invalid_input` means invalid fields, type or size. `unsupported` means the handler was not registered. `unavailable` means a dependency failed. Do not treat an absent modem as a failed login.
- 示例值仅用于理解报文。适配时请核对目标硬件、必填字段、单位、错误路径和调用方。检查缺省值与零值的区别，尤其是射频读数和流量统计。

## Field rules · 字段核对

`python3 tools/catalog.py --exact config_status` returns one row. Read `args` for wire types, [rules](../api/rules.json) for known constraints, and `response_example_types` for observed sample types. The examples are synthetic and do not enumerate every conditional field. Validate the inner object separately for JSON strings. See [developer checks](DEVELOPERS.md).

- 配置提交需要 32 位十六进制任务 ID，payload 为对象序列化后的字符串。配合 `config_submit/<kind>` 查内层字段。`config_status({})` 只返回当前会话最近任务或 idle，指定 ID 时校验归属。超时先查询同一 ID，勿重发。前端将兼容状态 confirmed 归一为 applied，仍须回读实际配置。
- 引导从 overview.setup_step 读取进度。若缺字段且已声明 setup_status，则读取其 step。仅接受 0–4 的整数。禁止把异常进度当作已完成。服务端也须限制未完成引导的访问。
- 按 [provider](PROVIDER.md) 区分权限、未找到、冲突和暂不可用。只读授权不能出现可执行写操作，后端还须拒绝直接写入。

## SMS read state · 短信已读

The [bridge](../companion/README.md) stores explicit marks separately from provider messages. Read `sms_list` for optional mailboxId semantics. The HTTP action `wlmb/api/sms_read_state` returns persistent=true after successful storage. 测试时需在新进程登录并刷新收件箱，确认两种状态均可恢复。

## Nested operations · 面板子操作

Query `python3 tools/catalog.py --exact panel_control` or `panel_read`. The `rules.operations` map lists fields by operation. A trailing ? denotes an optional field. The server separates read and write names. The device provider must validate each inner value and enforce operation-specific permissions.

网页 AT 使用 panel_read.settings 和 panel_control 的 at_prepare、at_execute。单独注册 modem_at 不会启用网页 AT。网页双频合一可传 enabled，小程序主机操作传 operation 对象。锁定后的重启保持由网页在 lock_execute 传 keepAfterReboot，缺省时保留已有策略。小程序调用和返回格式见[桥接表](../companion/README.md)。
