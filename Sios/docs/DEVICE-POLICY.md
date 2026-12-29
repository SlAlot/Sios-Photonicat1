# 设备能力声明

先在目标分支核对构建入口。默认构建读取 [adapters/device.json](../adapters/device.json)，`--features swrt` 读取 [adapters/swrt/device.json](../adapters/swrt/device.json)。两者互相独立。文件随 Rust 程序编译，改动后重新暂存。网页和在线设备不读取工作区文件。

## 从最小范围开始

下例适合先验证无线页面和只读电池的设备。保留实际需要的组，其余关闭。不要把此例直接覆盖到其他板型。

```json
{
  "version": 1,
  "wireless": true,
  "wired": false,
  "modem": false,
  "battery": "read",
  "usb": "off"
}
```

所有字段必填。版本只接受整数 1。未知字段、重复键和错误类型会导致测试与暂存失败。不要放入凭据、板号、APN、物理接口名或真实回包。字段定义和分派限制见 [core/policy.rs](../core/policy.rs)。

| 字段 | 可选值 | 限制范围 |
| --- | --- | --- |
| wireless | true / false | 无线、访客、中继、频段、相关事务和依赖无线的初始化向导 |
| wired | true / false | 有线 WAN、端口角色、IPTV 与网口展示。保留 LAN 管理入口 |
| modem | true / false | 蜂窝、模组、短信、信令及共用的 panel_read 和 panel_control。依赖这两个方法的主机操作也会受限 |
| battery | off / read / auto | 关闭、只读、按适配器与账号开放。电池写入必须另有 battery_policy 和 hardware_save |
| usb | off / host / uplink / auto | 关闭、仅主机与保活、再允许 usb_tether 上联、按原有适配器开放。只有 auto 允许 usb_output 和 hardware_save 的 usb 分区 |

`true` 和 `auto` 只允许继续探测。每项仍须有实现、依赖、硬件和会话授权。使用 Provider 时同步收窄 [provider.json](../adapters/provider.json) 的方法、能力与 kind，暂存会拒绝未注册方法。通用 USB 模式在 host 和 uplink 下只读，上联通过独立事务提交。光影猫使用同一 USB 页面，外口固定主机，内置模组始终由 QModem 管理。详见 [SWRT](SWRT.md)。

## 交付前核对

1. 用 `python3 tools/port-plan.py hardware_status hardware_save usb_tether --swrt` 记录本次目标和文件摘要。通用目标去掉 `--swrt`。摘要统一使用 LF，只用于辨认源码版本。
2. 按 [AI 接入流程](AI-PORT.md) 运行默认检查，再在新路径验证目标。定制通用适配器使用 `--custom`，光影猫使用 `--swrt`。不要用定制配置重写默认目录。
3. 对比编译后的 `sios list`、暂存 ACL、页面清单和两个账号的 `capabilities`。缺硬件与只读账号分别测试。检查关闭项的菜单、深链接、概览、直接 RPC 和共享写入口。确认禁用的请求未送达后端。共享方法仍可服务其他分区。
4. 先用模拟数据测试失败和恢复，再在有授权的设备核对真实接口、链路和配置。质量等级与信道质量分别保留字段来源。验收 USB 上联时同时记录内置模组实例和拨号状态。
5. 回退时恢复同一提交的声明、适配器和前端，重新暂存核对。只修改声明不会停用系统服务、撤销已应用的配置或改变在线设备。

这层限制覆盖 Sios 分派器及其已知字段。独立 CGI、小程序、自定义 Provider 内部操作、整机恢复和多线路策略中的成员都需要各自验证。新增复合写入要在执行端校验每个目标，不能只凭页面可见性放行。
