# 从原厂源码开始接入一台设备

**强制要求**　网络备份和网络聚合必须共用 [Sios 原生策略引擎](NATIVE-MULTIWAN.md)，保留当前 Sios 前端。禁止安装或调用 MWAN3 服务，只允许兼容其 UCI 数据。完整镜像必须通过 `python3 tools/check-native-multiwan.py ROOTFS` 才能交付这两项能力。

适合没有现成 Sios 机型实现的任务。这里用原版 SWRT 2.3 演练。若只想复现仓库里已有的光影猫版本，见 [现有机型验证](SWRT.md#first-run)。两种验证分开报告。

## 只给 AI 这一段

> 目标为【机型、硬件版本】，底包为【原厂源码 URL 和提交】。先核实两端版本，隔离已有机型适配器、页面、生成物和测试夹具。按 docs/FIRST-PORT.md 从底包建立接口证据表，用通用 Sios 组件先跑通一条真实读取，验证缺硬件、无权限和异常值。先测试底层写入的确认、冲突、独立回读及恢复，具备完整事务保护后再开放 Sios 写入。没有确认的功能列明缺口。只做源码和离线模拟，不触碰在线设备或发布。交付时区分原厂行为、Sios 实际接通、模拟和未验证。

## 先查谁拥有功能

逐项记录源码文件与提交、实际进程、调用接口、字段类型与单位、读写权限、锁、失败行为、独立回读和恢复办法。按 [AI 接入流程](AI-PORT.md) 逐项查询目录。不要把前端展示名当作设备字段，也不要靠包名或 UCI 模板推断运行状态。

| 功能 | SWRT 2.3 中的证据 | 新接入时仍要解决 |
| --- | --- | --- |
| 电源 | package/luci-app-swrt-power 的 rpcd 对象 luci.swrt_power 和 package/swrt-pcat-manager/files/power-client.c | battery 的 display_percentage 已经是百分比。percentage 是原始百分比。external_power 仅表示外部供电。错回包隐藏能力。策略和校准的并发保护需分别验证 |
| 物理接口 | files/etc/config/network 将 eth1 放入 LAN 桥，eth0 用作 WAN | 核实目标实际设备、桥、地址、角色、插线与健康状态。不能把例子写死到通用代码 |
| 无线 | files/etc/config/wireless 有两个 5 GHz 配置，一个启用 AP，另一个禁用并预留 STA | 根据运行时 PHY、区域、驱动和有效子信道确认能力。验证关闭再开启、缺卡、替换网卡、读写后另一频段不变 |
| 拨号与短信 | sources.lock.json 固定 QModem 外部源，files/usr/share/qmodem/swrt-scan-once 管理扫描 | 按锁定版本核对具体模组驱动和实例。配置中选中了 QModem 不代表 RM550V-GL 的型号、频段、QoS、短信转发均已支持 |
| 多线 | files/etc/config/mwan3 预设 wan 和 wwan，files/etc/hotplug.d/iface/95-swrt-qmodem-mwan 按 modem_config 与别名补入蜂窝线路 | 原始故障切换与多线分流分开验收。验证线路所有者、优先级、热插拔、失效、恢复和新连接分布。不要把蜂窝网卡二次识别为 USB 上联 |
| USB 与存储 | .config 选择了多个 USB 网络驱动，package/luci-app-swrt-disk-keepalive 提供保活 | 先分离内置和外置总线。缺少外口所有权证据时禁用操作。保活需排除系统盘，核对磁盘标识和进程 |
| 服务与升级 | .config、files、package、scripts、sources.lock.json | 区分客户端库和守护进程，核对镜像内服务、ACL、CGI、启动链接和恢复。保留管理路径，旧版本升级单独验证 |

## 可执行演练

在 Linux 或 WSL 的 Linux 文件系统内，用可信的全新 Sios main，按 [主机准备](PORTING.md) 安装依赖，另需 pkg-config、libglib2.0-dev、libjson-c-dev。首次编译允许 Cargo 获取锁定依赖。下方仅克隆原始标签，不运行上游整机脚本。

```bash
set -e
[ ! -f "$HOME/.cargo/env" ] || . "$HOME/.cargo/env"
rustup target add aarch64-unknown-linux-musl
mkdir -p out
work=$(mktemp -d "$PWD/out/first.XXXXXXXX")
git clone --depth=1 --branch v2.3 --single-branch https://github.com/SlAlot/Sios-Photonicat1.git "$work/original"
test "$(git -C "$work/original" rev-parse HEAD)" = 4f694aef87739a3fb3b2e1e333b593e90dedc13f
test ! -e "$work/original/Sios"
python3 tools/catalog.py --exact hardware_status
python3 tools/catalog.py --exact hardware_save
python3 tools/port-plan.py hardware_status hardware_save wireless wired --output "$work/plan.md"
python3 tools/first-port/run.py "$work/original" "$work/lab"
python3 tools/port-plan.py --from-stage "$work/lab/image" --output "$work/registered.md"
echo "$work/lab"
```

[演练脚本](../tools/first-port/run.py) 校验两份上游文件的 SHA-256，在临时目录用 SWRT_POWER_TEST 编译原始 C 客户端并运行上游的模拟 PMU。它另建源码目录，只选取通用组件，排除 adapters/swrt、机型脚本、专用 JS 和产品图。不传 --swrt，不用正式固件或在线接口。tools/first-port/native.rs 是从原版接口编写的只读示例，只供复现。新机型开发者先独立完成字段映射，再对照示例。

预期得到八项注册方法。硬件读数通过原版 C 客户端和模拟 ubus 进入 Rust，网络读数来自模拟 netifd。单独验证原版 UPS、过期修订、失败回退和恢复手动模式。演练版不提供 hardware_save，也没有开启电池策略、蜂窝拨号和网络写入。不得部署其中的 ubus 替身、fixture.json 或演练镜像。

安装 Playwright 和浏览器后运行下列命令。Windows 可将整个 lab 目录内的 fixture.json 和 image/www-sios 按原结构复制到本地，使用同一提交的工具，设置 SIOS_BROWSER 为 msedge。验收仅限模拟回放。

```bash
python3 tools/check-first-port.py "$work/lab"
```

## 新机型的退出条件

- 对每个方法比较原始读数、转换结果、capabilities、真实页面及直接 RPC。缺硬件、无授权、过期、零值分开测试。通用页面启动不应请求任何未启用机型的模块。
- 写入前先查底层实现是否原子校验修订号。独立的先查后写无法挡住其他管理员并发修改。没有锁和完整回退时保留只读。原版工具的写入测试不能替代 Sios 事务测试。
- 默认清单和自定义机型分开。标准构建运行默认验证，定制源码在独立目录按 [设备验收](DEVICE-PORT.md) 使用 --custom，勿覆盖标准 API 目录。不要把正式机型验证的结果合并到从零适配的完成率。
- 整机依赖、运行服务、硬件、真机写入、双线及 OTA 仍为独立验收项。按 [设备声明](DEVICE-POLICY.md) 关闭未实现功能，并记录能解除阻塞的具体证据。

## 演练验收与回退

| 功能 | 读取与权限 | 写入、回读与验证边界 |
| --- | --- | --- |
| 电池 | hardware_status，概览附带电量也要有该权限 | hardware_save 应拒绝。核对 74%、0%、回包不匹配和拒绝访问。浏览器检查入口、深链接、刷新和只读页面 |
| 有线与无线 | wired、wireless 分别授权 | 无网络写入。模拟链路断开和单个有效 AP，排除 STA 和密码。不能推断射频支持或真实连通性 |
| 基础管理 | capabilities、overview、device_identity、system_time、logout | 核对注册表和角色。模拟登录不能验证真实会话过期或注销 |
| 原版电源策略 | 仅在临时模拟控制器调用原版 status | configure 设置 UPS 5 分钟，独立读回应为 300 秒。拒绝旧修订，注入失败并核对策略，最后恢复手动并检查事件列表 |

演练只写新目录，保留输出供复核或单独丢弃即可。若演练失败，先对比原始客户端、RPC 和能力声明，再检查页面。若下一步准备对设备写入，须另行确认恢复通道、原始配置备份和逐项回退命令。

## 原生底层强制验收

所有设备必须执行[五项底层核查](NATIVE-PLATFORM.md)，覆盖设备暂停、代理与卸载、Sios-AI、通知及加速调度。必须检查真实数据来源、权限、回读和恢复。缺失或未实测的能力不得宣称已适配完成。
