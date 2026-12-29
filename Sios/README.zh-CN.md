# Sios · 网络面板

[English](README.md) · **简体中文** · [交给 AI 适配](AGENTS.md) · [一键生成接入记录与提示词](docs/AI-PORT.md) · [接口手册](docs/API.md) · [审核清单](docs/REVIEW.md) · [设备接入与验收](docs/DEVICE-PORT.md) · [光影猫一代适配](docs/SWRT.md)

Sios 是运行在路由器本地的 OpenWrt 管理面板。手机上看信号、改 Wi-Fi，电脑上排查网口、流量和设备状态，都可以用同一套页面。下图由通用版前端加载模拟数据生成，点击可放大。

| 电脑端 · 浅色 | 手机端 · 深色 |
|:--|:--|
| [![电脑端概览](docs/screenshots/desktop.png)](docs/screenshots/desktop.png) | [![手机端概览](docs/screenshots/mobile.png)](docs/screenshots/mobile.png) |

[开发者入门](docs/DEVELOPERS.md) · [AI 适配步骤](AGENTS.md) · [小程序接口范围](companion/README.md)

在电脑上运行 `python3 tools/demo.py`，打开[本地预览](http://127.0.0.1:8099/)，使用 root 空密码登录。数据和操作均为模拟，请勿输入真实凭据。

**[小程序 27 条接口映射](companion/README.md)** · [设备接入与验证](docs/DEVELOPERS.md)。仅开启设备支持并可验证结果的操作。

## 为什么用 Sios

- **一页看清网络。** 信号质量、频段、在线设备、物理网口、实时上下行和累计用量放在一起，方便判断问题出在哪一段。
- **在局域网内管理。** 静态资源随设备部署，登录和权限复用 OpenWrt 的会话机制，路由器上无需运行 Node.js。
- **按需移植。** 从只读状态开始，按[接口清单](api/v1.jsonl)逐项接入无线、短信、网络诊断等功能。未接入的功能可以隐藏。
- **配套微信小程序。** 接入蜂窝适配器并启用[小程序服务](companion/)后，在管理局域网内打开微信「网络面板」，厂商选 OpenWrt，地址填写 `路由器局域网IP:1117`，用管理员账号登录。

## 从哪里开始

| 想做什么 | 入口 |
|---|---|
| 接入设备服务 | [通用接口](docs/PROVIDER.md) · [信令解析入口](docs/SIGNALING.md)，采集和解析实现由适配者提供 |
| 移植到自己的路由器 | [部署与回退](docs/PORTING.md) · [最小示例](adapters/openwrt/mod.rs) |
| 交给 AI 适配 | [先读这一页](AGENTS.md)，再运行 `python3 tools/catalog.py wifi_power` 查目标接口 |
| 查看适配流程 | [示例](adapters/example/mod.rs) · [前端](web/) · [接口分发](core/main.rs) |

建议用路由器默认管理地址打开 Sios，**原有 LuCI 默认保留在 8080 端口**，用于维护和回退。确认不再依赖 LuCI 后也可精简掉。通用版起步时提供概览、设备信息、系统时间、无线与 WAN 只读状态、能力查询和退出登录。其他功能需按设备逐项适配。源代码不含私有信令解析或签名私钥。

欢迎个人学习、交流、非商业修改和自行编译。独立授权部分禁止商业使用、收费和交易，详见 [Sios 使用条款](NOTICE-SIOS.md)、[网络面板许可](companion/LICENSE)及各组件原有许可。
