# AI 接入与交付门槛

接入和交付必须执行 [AI 通用设备验收](AI-ACCEPTANCE.md)，按目标分别记录资源、运行证据和未测项。

每次接入都从当前 main 的 [设备流程](DEVICE-PORT.md) 开始。记录基线提交、设备版本、底包、恢复入口、允许操作的范围。无授权只做离线检查。现有页面只接数据、能力和权限，禁止构建时覆盖页面或用样机默认值填空。

## 先定边界

| 类别 | 必查项目 | 接入规则 |
| --- | --- | --- |
| 通用基础 | 原生 UI、拓扑、鉴权、配置事务、设备暂停、租约、流量账本、诊断、通知、AI、更新、LuCI、原生多线路 | 每项列出读取、写入、所有者和回退。缺依赖标缺失，禁止用缺硬件掩盖。只在 LAN 暴露管理端。 |
| 设备能力 | QModem、WiFi、WPS、网口角色、USB、电池、灯、按键、小程序 | 每项独立探测。按子操作区分主机和模组。换模组后旧缓存失效，禁止控制内置 USB。无能力同步关闭菜单、直达、RPC 和 AI 工具。 |
| 平台能力 | PPE、HNAT、WED、硬件限速、游戏识别、设备优先、代理转发 | 复用已验证的平台接口。先确认入口、出口、方向、实际卸载路径、驱动 ABI 和计数来源。无硬件限速时保留其他能力，禁止默认切到软件整形。 |
| 必须有人确认 | GPIO 极性、卡槽、电源、复位、5V、Flash、校准分区、寄存器和未公开 AT | 必须有板级证据和恢复办法。未经授权禁止写入。信令只接公开扩展接口。 |

## 离线清单

先运行 verify-port.py 到全新目录。下例适用于 SWRT。普通后端去掉 --swrt，并按实际事务登记补充每个 kind 的单项清单。定制机型须从自身的注册表获取 kind，禁止套用 SWRT 映射。

```sh
python3 tools/port-plan.py --swrt --from-stage out/new --inventory inventory.json --output review.md
cp -n inventory.json report.json
# 在 report.json 里逐项填入脱敏的证据位置与结论
python3 tools/port_evidence.py inventory.json report.json
```

模板必须从同一暂存目录重新生成，独立保存，不能用填写后的报告作模板。核对实际账号的 capabilities、sios list 和 ACL。声明中没有的方法另用 port-plan.py 精确查询，记录硬件缺失或未接入。模板中的 missing 是初始占位。报告和原始回包留在仓库外。

| state | 判定 |
| --- | --- |
| unsupported | 需要硬件依据及隐藏入口、拒绝深链接和直接调用证据 |
| missing | 尚未接入，记录原因及影响 |
| implemented | 已有实现，仍需核验运行条件 |
| partial | 明列实际支持的方向、协议和缺口 |
| offline | 需要模拟、桌面及移动端证据 |
| device | 需要真机读数、回读及业务连续性证据。写入还需授权、冲突和回退记录 |

每行填写 owner、hardware 和 evidence.scope。已接入项填写 freshness、rollback、evidence.denied、evidence.absent，写入填写 readback。离线和真机项另填 evidence.offline、desktop、mobile。真机增加 device、readback、continuity，写入再加 authorization、rollback、conflict。没有页面的接口写明对应调用方及不适用依据。校验器只核对结构、声明及证据字段，不能证明现场测量真实。缺少真机证据时不得声称真机通过。

## 必测回归

- 无模组、换模组、无 SIM、无缓存、过期、重复实例。拨号进程和默认路由不得被诊断操作接管。
- 单一上联弱网、第二条上线、断开与回切、优先级保存、重启回读、代理和直连并存。核对实际新连接分配。健康检测失败不能伪造物理断线。
- 无线开关、双频合一、未校时租约、计数重置、深浅色、手机和桌面、强制刷新及旧缓存。
- 拒绝权限、缺字段、陈旧版本、重复请求、丢失应答和回退。助手不得执行模型生成的 shell、文件操作、UCI 或 AT。写入通过管理页授权事务完成。只读结果需核对脱敏，禁止把隐私数据发给模型。
- 代理停启、网卡同名重建、管理员自定义队列、调度失效恢复。对照配置值、寄存器回读、选队、PPE 统计和实际收发。不能用其中一个替代其余结果。
