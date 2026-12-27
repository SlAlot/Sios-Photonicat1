# 信令解析接入口 · Signaling extension

[接入协议](PROVIDER.md) · [注册示例](../adapters/example/signaling.json) · [页面](../web/signaling.js)

通用 Sios 提供页面和已解析记录的接口。采集程序、解码器、设备协议和原始日志处理均由适配者提供。无需提供解析源码。默认不启用。只读接入可从 `signaling_status` 和 `signaling_packets` 开始，完整控制接口见示例。复制所需字段到 `adapters/provider.json`，编译并部署服务后重新登录。

已接入蜂窝模块时，从「网络 → 蜂窝网络 → 信令解析」进入。单独适配时入口在「网络」。没有状态接口时隐藏页面。浏览器只在用户操作时发出控制请求。开始、清空和重新协商需确认。

| Method | 权限 | 请求和返回 |
|---|---|---|
| signaling_status | 读 | 空参数，返回布尔 active、记录数 count 和不透明的 generation |
| signaling_packets | 读 | offset 从 0 开始，limit 为 1–200，均为十进制字符串。generation 来自状态。返回同一代记录和 more |
| signaling_start | 写 | filter 为 standard、slim 或 ps_only。duration 为字符串 0、30、60、120、300，单位秒，0 表示持续。服务端必须自行限制资源 |
| signaling_stop | 写 | 空参数，停止后保留可读取的记录 |
| signaling_renegotiate | 写 | 空参数，设备方负责具体操作和可用性检查 |
| signaling_clear | 写 | 空参数，禁止在记录中清空。服务端确认归属后清空并更新 generation |

控制操作成功后页面会重新查询状态。服务端不支持某种操作时不要注册该方法。时间、方向、协议名和摘要以文本显示，details 为可选 JSON。请在服务端隐藏用户身份、鉴权字段和敏感载荷。

```json
{"generation":"sample-1","more":false,"packets":[{"time":"12:00:00","direction":"DL","protocol":"Example","summary":"示例事件","details":{"note":"自定义字段"}}]}
```

当前页可直接导出 JSON。离线查看读取带 packets 数组的 JSON，最大 4 MiB，文件留在浏览器内。原始二进制需由设备方先行解析。

## 可选的独立下载服务

若需要完整历史或原始文件，单独实现 `GET /cgi-bin/sios-signaling-export?type=history&generation=sample-1`，再声明 features 中的 `signaling_export` 并启用记录读取。history 返回上述 JSON 格式，raw 返回二进制。generation 只作为服务端索引，禁止解释为文件名或路径。下载处理器必须单独验证 Bearer 会话、signaling_packets 读权限、记录归属及原始日志导出授权。未获权限返回 403，记录已过期返回 410，响应禁止缓存。默认包没有此 CGI。

Run `python3 tools/catalog.py signaling` for the exact RPC and HTTP fields. A third-party implementation supplies all capture and decoding. No decoder or private sample is bundled.

## Local checks · 本地验收

`python3 tools/check-ui.py` uses synthetic records for pagination and export. A generation conflict must discard stale records. Check missing, expired and other-session access before connecting a real exporter. The demo includes no decoder.

模拟分页与导出只用于验证交互。接入方自行提供解析、记录权限与导出处理器。切换记录代次或收到 conflict 时清除旧记录，提示刷新。
