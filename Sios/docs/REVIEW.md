# 独立 Sios 通用版审核清单

[首页](../README.zh-CN.md) · [API 对照表](API.md) · [逐项查询](../tools/catalog.py)

本次审核范围为当前源码树。私有仓库历史中仍有旧设备实现。发布前需另行检查历史内容和授权范围。

| 类别 | 数量 | 当前交付 |
|---|---:|---|
| Sios RPC | 91 | 方法名、字段类型、ACL、请求与响应示例，含以下 7 个默认注册方法 |
| 配置业务 | 32 | config_submit 的不同 kind，共用任务查询，默认未启用写入 |
| CGI | 5 | 上传、信令导出与插件会话的调用约定，通用包未安装处理器 |
| 微信小程序 | 27 | 配套服务 HTTP 接口，独立编译，蜂窝能力由目标适配器提供 |

默认注册 overview、capabilities、logout、device_identity、system_time、wired、wireless。没有 WAN 状态或没有 AP 时相应入口会隐藏。其余 84 个 RPC 可通过[本地适配服务](PROVIDER.md)接入，需设备方实现，不能用接口数量判断设备已有能力。未包含私有信令解析器。

[信令接入](SIGNALING.md)包含六个 RPC 和一个导出约定。合计 155 条，包括 32 种配置操作，不能将它们都算作独立的 RPC。

## 复核步骤

- [ ] 按[开发者指南](DEVELOPERS.md)运行 `python3 tools/check-ui.py`，检查两种视口、只读权限、引导、任务恢复和信令冲突。
- [ ] 对照[桥接表](../companion/README.md)确认小程序 27 条路径的权限、能力声明和实际回读。

- [ ] 运行 `python3 tools/check-provider.py` 验证外接服务和权限拒绝。实际设备还需复核数据、配置回读和信令导出权限。

- [ ] 在干净 Linux 目录按 [部署文档](PORTING.md) 构建，检查生成的 ACL 与 `sios list` 一致。
- [ ] 运行 `python3 tools/check.py` 和 `cargo test --locked`。用 `python3 tools/screenshots.py` 复核两种屏幕与缺少功能时的深链接。截图使用模拟数据。
- [ ] 执行 `cargo test --locked --manifest-path companion/backend/Cargo.toml`。在真实管理局域网验证小程序登录、读取、退出和权限隔离。
- [ ] 在目标测试机验证实际 rpcd 会话、LuCI 8080 回退、只读用户、访客隔离、IPv6 和断电恢复。逐项验证配置写入的权限、超时、失败回滚与回读。
- [ ] 公开前检查仓库历史、密钥、第三方素材、赞赏码、许可和截图。保留上游许可及作者声明，未经确认不公开。

- [ ] 在全新副本运行两个 try-port 示例，使用 check-profile 验证目标权限和页面清单。
- [ ] 按小程序指南运行 disk_restart，检查重启回读、换卡隔离以及存储错误。
