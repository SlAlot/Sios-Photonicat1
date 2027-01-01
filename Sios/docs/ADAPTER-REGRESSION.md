# 跨设备适配与回归检查

Use the existing signed-in session and the registered adapter. Read back changes from the authoritative source. Missing evidence means unverified. Leave optional features disabled until the device implements the complete contract.

## 从干净源码接通首页与定时页面

先按 [主机准备](PORTING.md) 配置 Linux 或 WSL 的 Rust 工具链、Python 和 Node。下方命令在仓库根目录执行，使用新的输出目录，保留原有 adapters/provider.json。首次构建允许 Cargo 下载锁定依赖。

```sh
rustup target add aarch64-unknown-linux-musl
python3 tools/verify-port.py aarch64-unknown-linux-musl out/lab-preflight --preflight
python3 tools/check-adapter-lab.py out/adapter-lab --serve
```

需要无界面验收时省略 --serve。脚本在新目录生成声明，交叉编译目标程序并校验注册、ACL 和页面。它另用主机版 Rust 程序、模拟 ubus 和临时 Unix 套接字处理请求。目标程序保留正常套接字路径。模拟器只监听本地环回地址，运行期间仅用空白测试登录。不要输入真实密码，不要将演练输出安装到设备。

在另一终端用安装了 Playwright 和 Chromium 的 Python 执行 `python3 tools/test-adapter-lab.py URL`，URL 换成脚本最后打印的完整地址，保留末尾斜杠。Windows 已安装 Edge 时可在同一版本源码目录用 PowerShell 执行 `$env:SIOS_BROWSER="msedge"` 后用 python 替代 python3。完成后在原终端按 Ctrl+C。重跑换用新目录。

最小外部服务声明如下。设备声明还需允许 modem，旧设备不声明这些可选能力时保持原样。

```json
{"methods":["overview","cellular","panel_read","panel_control"],"features":["traffic","lock_schedule"]}
```

- 首页使用 overview.system 的 traffic 和 rates。查看 [Rust 计量示例](../companion/backend/examples/wan_overview.rs)。模拟有线和蜂窝，蜂窝再以相同 ifindex 出现一次。预期下行 1,000,000 B/s，上行 250,000 B/s，账本恢复后总计 5,000,000 B，蜂窝 2,200,000 B。示例不安装路由策略。提供实际聚合与备份时还须按 [原生多 WAN](NATIVE-MULTIWAN.md) 核对完整根目录和真实出口。
- 蜂窝页面从 cellular 读取 modem、radio 和 capabilities。仅开放已实现的 lockBand 或 lockCell。panel_read 的 method 为 lock_status，带 modem 和布尔 force。先回传 job，再用 control_result 和 job 查询，完成时返回下面的 data。任务按 owner 隔离，拒绝其他会话读取。groups.NR.mode 为整数，0 表示当前未锁定，availableBands 给出可选频段。
- 测试覆盖拒绝单项权限、同一时段冲突、旧 previous、跨会话读任务、PCI 为 0、重载后再次读取和删除。模拟规则只保存在内存，不启动调度器。设备交付前还要验证断电恢复、实际定时执行和 OTA 保留。

```json
{"state":"done","result":{"groups":{"NR":{"mode":0,"entries":[],"availableBands":[78]}},"lockSchedule":[]}}
```

## 定时锁频与锁小区

只有同时注册并获准调用 `cellular`、`panel_read`、`panel_control`，且 provider 主动声明 `features: ["lock_schedule"]` 时才接入。旧设备保持原来的手动操作。通过 `panel_read.lock_status` 的任务结果返回 `lockSchedule` 数组，无任务也应返回空数组。缺字段、过期或有错误时隐藏编辑入口。可选 `lockScheduleResult` 包含最近一次的 `slot` 和 `status`，避免写入卡号等敏感信息。

调用 `panel_control` 时 method 为 `lock_schedule_save`，payload 是以下对象的 JSON 字符串。首次保存示例中，周六和周日晚间锁频，次日早晨恢复自动选网。

```json
{"modem":"slot1","previous":[],"rules":[
  {"days":"67","time":"22:00","enabled":true,"operation":{"mode":"band","rat":"NR","entries":[{"band":78}]}},
  {"days":"17","time":"07:00","enabled":true,"operation":{"mode":"automatic"}}
]}
```

- 按设备本地时间执行，星期一至日用 1 至 7，升序无重复。最多 16 条，启用中的任务不能占用相同星期和分钟。跨午夜恢复是独立任务，编辑或删除其中一条时核对另一条。
- 频段支持 LTE、NR 和 NR_NSA，小区仅 LTE 或 NR，条目至少有整数 pci 和 arfcn。按设备能力校验 band、scsType、目标频段和信道组合。通用核心只校验结构、范围和冲突。
- 适配器须在同一互斥区核对 modem、权限、硬件能力和 previous，全量原子替换，冲突时拒绝。同步返回保存回执或返回 job 等待 control_result。前端强制回读确认，不自动重发。
- 保存不触发即时锁定。设备端负责执行、同一分钟去重、重启不补执行、配置备份和 OTA 保留。停用或删除不解除当前锁定。真实锁定可能断网，须在独立测试机验证。控制服务和执行器未接通前不开放该能力。

光影猫的 [QModem 适配和验证](SWRT.md#光影猫的定时锁定) 使用相同入口。AI 适配其他机型时先核对真实拨号所有者、实例和锁定协议，再决定是否开放定时任务。不要复制其他型号的写入指令、推算未上报能力或另设 cron 脚本抢占串口。仅有前端、模拟器或权限不构成执行器。必须验证保存不立即写入、运行时复核能力、忙时跳过、回包丢失不重发、重启不补执行、备份恢复和跨会话隔离。

定时计划须同时验收 OpenWrt 保留配置和 Sios 设置导出。光影猫沿用 `settings_backup_export`、`settings_backup_inspect`、`config_submit/settings_restore` 和 `config_status`。只导出非空规则和匹配摘要，按已有锁定权限控制，禁止把运行记录、设备路径、SIM 资料和原始 AT 指令放入计划。不得为导入新增公开写接口。预览及提交复核板型、模组归属、权限、静态协议能力和冲突，写入前比较规则快照，执行时另核对实时能力。以模拟模组断言导出、预览、恢复不发送 AT、不重拨，恢复当分钟不执行，下个匹配时刻只执行一次。覆盖旧档缺项、禁用任务、其他模组保留、权限撤销、超时不重试及私有文件重启回读。运行 `python3 tools/test-lock-backup.py "$OUT/www-sios"` 检查桌面与移动端下载、预览及确认。

## 设备读数与兼容性

| 项目 | 接入约定与验收 |
| --- | --- |
| Wi-Fi | 首次从开放网络合并时检查密码、SSID 和各成员加密方式。建议提供布尔 has_key，不返回密钥。切回独立时原成员均应存在且取消配对，单独改名不能修改其他成员。区分设置的频宽与实际运行频宽。 |
| 中继与配置 | 逐频段核对扫描，缓存结果标注 cached，部分失败保留其他结果。读取任务失败不延长原截止时间，不重复写入。 |
| SIM 与短信 | SWRT RM550 复用串行 AT 通道，保留内部字母并统一大小写，只对 19 位数字后的填充 F 做裁剪。缺读数不当作换卡依据。验证同卡重连、真换卡、收发、长短信与转发去重，不在日志输出卡号或正文。 |
| 可配置网口 | 只有具备角色信息的共享端口显示配置角色。SWRT 首次读取建立基线，未知值打断确认，稳定变化才通知，同一口的短时抖动合并。真实物理掉线仍需对照驱动日志。 |
| OTA | 安装前保留 bootId、当前版本和 release.imageId。重连后核对 bootId 已变化并比对设备 imageId，镜像标识是 64 位十六进制字符串。未提供目标标识时只允许不同版本且当前版本等于目标的回退判断。同版本缺证据不能判成功。设置恢复单独核实。 |
| 多 WAN | 使用 companion/backend 的 wan_meter::Sample 和 traffic::MultiWan。每轮对每个独立三层出口提供设备名、正 ifindex、收发累计字节及是否蜂窝。仅在同一网络命名空间内按 ifindex 去重。不要同时提交隧道及承载口，也不要给已合并硬件计数的接口再加 PPE。 |
| 统计接入 | sample 返回 all 与 cellular 的收发差值，速率按单调时钟间隔换算。partial 表示出口变化或计数重置，未观测不能按零速率处理。public 用于总量，cellular 用于套餐。checkpoint 的两个账本成对保存，恢复后首次只建基线。原有单 WAN 采样不自动切换，需由设备端明确选择出口。 |

## 回归命令

在仓库根目录执行，输出目录使用新路径。浏览器用 Python Playwright，安装 Edge 时可设置 CHROME_CHANNEL=msedge。

```sh
python3 tools/verify-port.py aarch64-unknown-linux-musl /tmp/sios-base-check
python3 tools/verify-port.py aarch64-unknown-linux-musl /tmp/sios-swrt-check --swrt
sh tools/test-sim-token.sh
cargo test --locked --manifest-path companion/backend/Cargo.toml wan_meter
python3 tools/test-lock-plan.py
python3 tools/test-sms-editor.py
python3 tools/check-port-ui.py /tmp/sios-swrt-check
```

离线暂存只证明接口和构建路径。完整根目录、原生多 WAN 引擎、真实无线与短信、升级后持久性仍按 [设备验收](AI-ACCEPTANCE.md) 分项记录。

### 多出口首页字段

在已有采样周期内调用一次 `MultiWan::sample`，同一份返回值调用 `Change::rates(elapsed)` 写入 `overview.system.rates`，以字节每秒返回 downloadBytesPerSecond 和 uploadBytesPerSecond。elapsed 是相邻两次采样的单调时钟间隔。间隔超出 0.2 至 30 秒、样本不全、接口代际或归属改变时速率返回空，其他稳定接口的差值仍计入账本。无效的 ifindex 或空设备名不参与累加。

将 `MultiWan::public()` 放在 `overview.system.traffic`。今日、本月各提供总字节和 DownBytes、UpBytes 分项。旧账本没有方向记录时保留总量，todayPartial 与 monthPartial 各自保持到对应结算周期结束。partialSample 只描述当前采样是否完整。每次持久化后调用 `set_persistence_ok` 报告成对保存结果。单出口服务继续使用原路径，不在浏览器累加计数。

### 交付清理

通用检查通过 `tools/check-web-assets.py` 从 index.html 核对脚本和样式引用。设备独立入口应在适配器提供，不要将设备测试页放进 web。SWRT 的 verify-port 会运行 SIM 标识测试，附加 --ui 时对暂存目录运行短信编辑器和定时锁定测试。
