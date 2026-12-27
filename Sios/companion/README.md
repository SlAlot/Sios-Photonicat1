# 网络面板 · WeChat companion

[HTTP contract](docs/api-contract.json) · [Sios bridge](backend/src/bin/sios-panel.rs) · [License](LICENSE)

Build from the repository root with `cargo build --release --locked --manifest-path companion/backend/Cargo.toml --bin sios-panel`. For cross compilation add the same Rust target and linker as the Sios binary. The service is optional and staged separately. Run just one listener for the target management LAN. Restrict TCP 1117 to trusted clients, including through any firewall or bridge. Keep rpcd and ubus available. Check LAN resolution and authentication on the target before installing a startup service.

The program uses the companion HTTP login and scoped rpcd sessions for Sios calls. Return a stable nonempty `overview.radio.modemId` and the device model in `overview.radio.model` when cellular hardware exists. Advertise only implemented features in `overview.panel`. Without a modem ID cellular actions stay off. Host operations can run on a router without a modem.

手机连接管理局域网，在微信打开「网络面板」，选择 OpenWrt，输入局域网地址和端口 1117，使用管理员账号登录。网页登录和小程序会话各自独立。请勿向公网开放该端口。

## Bridge coverage · 接口映射

All 27 paths have bridge handlers. Only health and login are public. POST requests use JSON and authenticated operations require a Bearer token. Query the current capabilities after login. A handler can still return unsupported when a device lacks the requested feature.

表中 `job` 表示使用同一登录会话请求 `/api/control_result`，传入返回的 job，直到 done 或 error。pending 时等待。等待超时先回读，写入不可自动重发。参数和重试约定见 [HTTP 协议](docs/api-contract.json)。

| Path | Sios mapping · 对接入口 | Reply · 回执 |
|---|---|---|
| `/health` | Local protocol and version | direct |
| `/api/login` | rpcd login + access check | direct |
| `/api/logout` | Revoke session and pending approvals | direct |
| `/api/status` | overview + wireless | direct |
| `/api/settings` | Local cache interval + panel_read.settings when AT is available | direct |
| `/api/diagnostics` | Local uptime and redacted events | direct |
| `/api/refresh` | panel_control.refresh | job |
| `/api/at_prepare` | panel_control.at_prepare | direct |
| `/api/at_execute` | panel_control.at_execute | job |
| `/api/lock_status` | panel_read.lock_status | job |
| `/api/lock_prepare` | panel_control.lock_prepare | job |
| `/api/lock_execute` | panel_control.lock_execute | job |
| `/api/network_mode_status` | panel_read.network_mode_status | job |
| `/api/network_mode_prepare` | panel_control.network_mode_prepare | job |
| `/api/network_mode_execute` | panel_control.network_mode_execute | job |
| `/api/host_prepare` | panel_control.host_prepare | job |
| `/api/host_execute` | panel_control.host_execute | job |
| `/api/control_result` | Owner-scoped job lookup | direct |
| `/api/sms_list` | Current mailbox cache | direct |
| `/api/sms_read_state` | Persistent read and unread overrides | direct |
| `/api/sms_refresh` | sms_list → mailbox cache | job |
| `/api/sms_settings_prepare` | panel_control.sms_settings_prepare | job |
| `/api/sms_settings_execute` | panel_control.sms_settings_execute | job |
| `/api/sms_prepare` | Local send confirmation or panel_control.sms_prepare for delete | send direct / delete job |
| `/api/sms_execute` | sms_send or panel_control.sms_execute for delete | job |
| `/api/sms_forward_settings` | sms_forward_settings | direct |
| `/api/sms_forward_configure` | sms_forward_configure | job |
## Device responsibilities · 设备适配要求

`panel_read.X` means call `panel_read` with `method=X`. For `panel_control.X` pass `method=X` and serialize the payload object once as JSON text. The provider may return a final object or a 32/48 hex-character job ID in `job`. Poll provider jobs via `panel_read.control_result` with the same operator session. Return settings and AT preparation directly. The companion has its own HTTP job IDs. Keep the two namespaces separate.

| overview.panel | Behavior · 行为 |
|---|---|
| at, atWrite | 查询需要 at。写操作还需 atWrite 和 settings.allowUnsafeAt，默认关闭。设备端逐条验证指令、权限和模组身份。 |
| networkMode | status 提供 revision 和 options。prepare 仅接受当前选项，返回相同 revision，execute 再核对。 |
| wifi, deviceBlock, trafficLimit | 主机操作分别允许 wifi_edit / wifi_unify、device_block、traffic_limit。不要开放任意系统命令。 |
| bandLock, cellLock | lock_status 提供 bandGroups。按 operation 类型分别核实设备支持的频段和小区能力。 |
| sms, smsSend, smsDelete | 读取、发送、删除分别授权。先 sms_refresh，再 sms_list。已读与未读标记随收件箱刷新恢复，详见下文。 |
| smsReceivingConfigure | 仅在已验证的模组上开启。准备阶段绑定 IMS 原状态和实例，执行时复核，变更后重新读取。 |
| smsForward | 需要转发服务。pollSeconds 映射为 interval 字符串。receiveEnabled 缺省时保留原设置。响应仅返回 tokenSet。 |

Use unpredictable one-use confirmations scoped to the authenticated owner, actual device instance, operation and revision. Revalidate inside the provider on execution, including IMS state and any permission changes. The bridge keeps an additional binding for up to 30 seconds. Return the same operation without passwords in user-facing summaries. Never log payloads. Keep raw credentials out of job results.

短信删除只接收当前缓存中的公开 ID。数值 ID 转成 64 位十六进制，字符串 ID 使用 UTF-8 字节的 SHA-256 十六进制值。适配器必须按相同规则定位唯一记录，并将内容指纹和模组实例绑定至一次性确认。执行前重新核对，存储槽复用时拒绝。没有安全删除能力时关闭 smsDelete。标记已读及删除要求三分钟内的快照。

验证命令为 `cargo test --locked --manifest-path companion/backend/Cargo.toml --bin sios-panel`。测试用模拟总线经过实际请求处理器，不接触手机、运营商、Modem 或真实系统设置。

## Persistent SMS marks · 已读状态持久化

The optional sios-panel service keeps the last 192 explicit read/unread overrides across service restarts. A newly started service needs a successful sms_refresh before sms_list. Marks belong to the administrator mailbox across sessions. They do not change modem storage. The browser demo remains in memory.

- 首次读取时，服务在可写的持久化 /etc 下创建 `/etc/sios-panel`。目录归 root 所有，权限 0700。文件 `sms-read.json` 为 0600。仅保存格式版本、消息指纹和未读布尔值。旧缓存无法从已退出的进程恢复。
- 消息指纹来自模组标识、邮箱、消息 ID、存储区、方向、收发时间、号码和正文。请在 `sms_list` 结果顶层返回可选的 `mailboxId`，使用稳定且不含隐私的 1–128 字节字符串，换卡时变更。不要使用手机号、IMSI 或每次刷新都变化的 smsRevision。缺省时，同一模组中字段完全相同的消息无法区分不同 SIM。
- `POST /api/sms_read_state` 沿用 modem、id 和 unread。成功返回 saved 与 persistent 均为 true。相同值重复提交不重写文件。达到上限后移除最早变更的标记。删除短信后只保留有限的历史指纹。
- 目录不可访问或文件损坏时，收件箱仍能读取。检查 `sms_list.readStateAvailable` 和写入结果。写失败时不修改缓存，不覆盖损坏的文件。检查目录权限、剩余空间和文件系统挂载，先备份再处理损坏的状态文件。清空配置或刷机未保留该目录时标记会丢失。

On Linux with unprivileged user namespaces, exercise the real file permissions and three process launches from the repository root. This isolated test uses a temporary directory. Never run it against a live mailbox.

```sh
cargo test --locked --manifest-path companion/backend/Cargo.toml --bin sios-panel
unshare -Ur cargo test --locked --manifest-path companion/backend/Cargo.toml --bin sios-panel disk_restart -- --ignored
```
