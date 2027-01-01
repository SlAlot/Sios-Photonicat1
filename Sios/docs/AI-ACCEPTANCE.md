# AI 通用设备接入硬性验收

根据[跨设备回归检查](ADAPTER-REGRESSION.md)记录能力缺失、只读、过期、保存冲突与回读结果，区分离线验证和实机验收。

每个新设备先交一份差异表，再逐功能实现。沿用 [设备接入](DEVICE-PORT.md)、[原生底层](NATIVE-PLATFORM.md) 和 [多线路](NATIVE-MULTIWAN.md)。本页补充运行证据。任何示例 profile 都只代表目标要求。不得由文件名、SoC、单一队列数量或参考设备的测试推导支持。

## 初次接入与复现

Linux 或 WSL 需要 Rust 2024 工具链、Node 18+、Python 3.10+。从 main 的干净目录开始，记录提交、目标原始源码和补丁版本。对目标根目录及可信离线发布目录按需运行以下命令。不要把签名私钥交给验收工具。

```sh
cargo build --locked --release --manifest-path tools/portctl/Cargo.toml
ctl=tools/portctl/target/release/sios-portctl
p=tools/portctl/profiles/photonicat.json
"$ctl" probe-device "$ROOTFS"
"$ctl" audit-port "$p" "$ROOTFS"
python3 tools/verify-port.py aarch64-unknown-linux-musl "$NEW_OUT" --swrt --profile "$p" --rootfs "$ROOTFS"
python3 tools/check-native-platform.py "$ROOTFS"
```

- 若设置 CARGO_TARGET_DIR，使用该目录的 release/sios-portctl。普通适配去掉 --swrt 并替换 target。用 --ui 或独立浏览器套件测试产物。不得在原始源码目录直接套补丁。
- probe-device 只读本地目录。离线镜像通常没有运行态 sysfs、板名和接口。空结果保留未知。实机需获授权并使用目标架构工具。audit-port 检查已声明的必要文件、非空内容、执行位、ELF 头、启动链接、实际页面入口、调度读写 ACL、多线路服务冲突和已有板名，不运行目标文件。输出的 runtime_verified 固定为 false。格式检查无法证明服务存活、依赖完整或权限生效。
- --profile 与 --rootfs 必须成对提供。前者指向评审过的目标 JSON，后者指向**同一次构建的完整根目录**。暂存 overlay 不能替代根目录。尚未组装整机时同时省略这两个参数，单独记录未验项目。--preflight 仅检查参数、目标声明与主机依赖。使用其他构建的目录只能回归验收工具，不能作为新版本的交付证据。
- 参考 tools/portctl/profiles，按实际 ELF 目标填写 arch，独立事务引擎设 split_engine 为 true。clients 为 true 时必须具备完整指纹服务。scheduling 选择 off、observe 或 hardware。缺依赖应补包或明确交付范围，禁止修改预期来消除报错。
- 分开记录静态检查、模拟、真机只读、真机写入回读、故障回退。每条记录写清功能、RPC、kind、ACL、权限拒绝结果、预期、实测、未测项、回退和版本。没有证据禁止标为通过。失败保留原断言，修复后在新目录重跑。

SWRT 目标必须在 profile 中声明 swrt 为 true，并传入 --swrt。工具校验架构和模式后，逐项比较暂存文件的内容、类型、执行位与链接目标。独立复查用下列命令。

```sh
"$ctl" match-stage "$NEW_OUT" "$ROOTFS"
```

记录 stage_sha256、条目数与最终镜像摘要。额外系统文件不参与暂存比对。保留原始暂存目录，无法复现同一份产物时先排查版本、构建参数、打包改写与权限差异。禁止用待验镜像反向生成对照目录。完整客户端识别的依赖准备见 [SWRT](SWRT.md#准备完整客户端识别组件)。

## 资源测量与验收记录

经授权后，在目标 Linux 上选定服务进程与实际传输接口，分别在停用、空闲、带载、恢复后取相同长度的窗口。每次采样仅读取起止两组计数，不驻留、不主动制造流量。

```sh
"$ctl" measure "$PID" "$IFACE" 15
```

- 窗口限 1 至 60 秒。记录整机忙碌占比、目标进程占整机 CPU 的比例、首尾 RSS（KiB）、主线程上下文切换、接口收发速率（bit/s）与丢包增量。进程重启或接口重建时重测，缺失值保留未知。RSS 端点不能代替峰值，速率无法证明硬件加速或游戏时延改善。
- 对照设备规格和现有固件预先写明 CPU、内存与丢包预算。记录相同负载下的差值、实际时延和路径计数。仅有观察能力时关闭写入，禁止回退到软件限速。调度关闭时核对轮询已停，过期读数不得显示生效。只合并同会话同取消范围的并发只读请求，写入后必须回读。
- 小程序模组采集每轮轮转最多四个实例，无实例或发现失败时退避至最多 30 秒，恢复后回到配置间隔。实测热插拔、串口复用和拨号连续性，不能用模拟匹配替代。
- 标记 device 时在 evidence 补齐 dependencies、recovery。有页面时还需 stale、dark、light。概览、蜂窝、备份、聚合、队列、卸载与 SQM 需 baseline、load、budget。蜂窝与模组读写需 portReuse、dialContinuity，队列读写需 disabledPolling、pathCounters。config_submit 各 kind 按对应回读方法验收。写入必须有暂存写授权，并验证实际会话、冲突和回退。
- 填入可复核的脱敏记录或引用，禁止占位和编造实测值。工具只能检查声明结构与授权清单。缺真机证据时保留 offline 或 partial，并列出未测路径。

### 实时状态与配置事务

写入前获取独立的新读数，或由设备原子校验最新版本与对象身份。刷新失败、数据过期、对象变更时停止提交，允许重新读取，成功恢复后再开放操作。写入成功必须核对实际状态，结果未知时先按任务 ID 查状态，禁止自动重发。

非 SWRT 使用 tools/port_evidence.py 的 native_sources 对照原生 UI。新 kind 逐一核对，不同名的读取方法需显式登记。提供方声明了配置事务时只展开其声明的 kinds。SWRT 使用目标 port-kinds。重新生成模板后核对 readback、config_status 的读取授权和 config_submit 写授权。readbackGranted 仅表示暂存清单具备相应权限，实机仍须验证同一会话确实能读取和提交。禁止用手填回读方法替换模板契约。

## 目标差异

|目标|优先核对|不能继承|
|---|---|---|
|Air6|原生多线路服务名、队列计数、A/B 分区、模组控制权|外部 QModem 管理假设|
|改装 C8-600|512 MiB RAM、128 MiB 闪存、板号与布局、第四口、内置 USB 或板内以太网数据路径|对外 USB 功能、其他设备的 IRQ 表|
|光影猫一代|板载与外置无线、内置模组和外口隔离、电池、存储、外部上联|MTK 队列、USB 对外供网、由吞吐推导的限速能力|

## 调度与资源

1. 逐方向列出蜂窝、以太网、Wi-Fi、代理的实际进出接口、卸载驱动、队列可写范围、匹配计数器和所有者。普通网卡 TX 队列、RFS 和 IRQ 分配均不能证明流量进入优先队列。光影猫默认只观察。无可靠采样源则关闭相应入口，禁止后台启动软件整形补偿。
2. 把配置开启、运行就绪、疑似游戏、交互保护、硬件命中分开。只有同一流和方向、样本新鲜、路径验证、写后回读一致、对应包计数增长才能声称命中。计数复位、换出口、超时或驱动故障立即撤销命中。不能把历史字节当作当前游戏。复测语音、视频、下载和代理旁路。
3. Rust 参考库位于 tools/portctl/src/lib.rs。analyze-flow FILE 接收单条双向 UDP 流的匿名增量 JSON 数组，字段为 down、now_ms、elapsed_ms、bytes、packets、known。时间为单调毫秒，方向与已知应用标记为布尔值，先排除 DNS、RTC、QUIC 和 NTP。最多 64 KiB、512 条。不抓包，不发 AT，不写队列。接入现有采样器时按流隔离、限制表长、到期淘汰。禁止逐包启动进程。
4. 同一设备同一拓扑下分别记录关闭和开启后的空闲、单向、双向饱和及恢复期 CPU、RSS、唤醒、丢包、吞吐与延迟分位数。记录采样周期和基线。禁用时停止附加采样，空闲退避，复用已有事件和缓存。设定目标机预算，超限回退并记录差异。不得声称本机单元测试证明路由器性能。

### 调度页面和按需观测

- 在 PC 和手机上模拟 hnat_qos 正常返回、失败、stale、恢复、禁用。sampled 或兼容字段 handshake_samples 是采样计数。正整数可表示已采样，布尔值、缺失值和异常数字无效。历史采样与当前硬件命中分开记录。失败或过期必须撤下旧的保护状态。hnat_qos_save 需要写权限，保存后查 hnat_qos，过期回读不得判成功。停用后核对无追加轮询。
- 获得授权后，可在目标 Linux 运行 `sios-portctl observe-games "$LAN_CIDR"`。只使用已有 nf_conntrack 计数，每秒一轮共五轮，每轮上限 512 KiB、表长上限 256 条。按实际 LAN 前缀过滤双向 UDP，排除常用基础服务端口，只输出汇总。读取失败、缺少计数、样本被截断或卸载绕过统计时不得据此排除游戏。partial 表示截断，suspected_flows 为 null 表示没有可计数的流。
- 此命令不常驻、不修改内核计数选项、不写队列。疑似交互流也可能来自语音或视频。禁止将诊断命令接入页面轮询、启动项或直接用作游戏加速开关。

## 必测故障

- 复用原组件及文字，核对手机和 PC、两种主题、强刷、勾选后轮询、排序保存与放弃。关闭功能后检查菜单、深链接和直接 RPC。禁止复制整页。双频合一按实际配置判断，按每张无线卡的监管域和驱动能力验证信道、频宽、关停与恢复。
- 接入设备从当前 LAN、物理成员与 AP 关联获取。核对访客、陈旧 ARP、双栈去重、用户别名、漫游、离线和校时前租约。指纹只辅助识别。按 adapters/native-clients/openwrt.config 核实目标源中的包名与依赖，单独构建同 ABI 的服务。缺少服务必须记录。禁止复制异机二进制或覆盖自定义 dnsmasq 配置。
- QModem 独占拨号。用实例、总线、控制口、数据 ifindex、型号及插拔代次约束查询。换卡、换模组、同名串口复用、飞行模式和拨号期间必须拒绝旧任务。仅允许实测白名单机型的额外邻区查询，超时退避。区分 CQI、QCI 和 5QI，别名注明原字段，缺失不补造。禁止让硬件检测改写卡槽或供电。
- 单蜂窝弱网不得切空路由。验证断线、恢复、同网段冲突、优先级持久化、聚合分流和停用回退。核实 QModem 会话未重拨。冷启动检查监听、IPv6 地址就绪、校时、接口 teardown、IRQ。adapters/openwrt/patches 中的三项补丁分别针对 OpenWrt、QModem 和 dnsmasq 源目录，仅对匹配版本先做 patch -p1 --dry-run -F0，并复核上下文与现有修复。不得自动覆盖发行版服务。
- 电池与按钮按真实硬件启用。WPS 以 hostapd 确认为准，核对到期、成功和取消后的指示灯恢复。无电池不发电量轮询。
- 在线升级检查仓库、版本规则、设备、分区、文件系统、可用空间、下载失败、校验失败和旧版升级。C8 单资产签名清单使用下方命令，公钥来自独立可信来源。测试篡改、错误版本和错误布局。其他清单格式须单独实现验证。光影猫加速模式优先直连查询发布元数据。若标签信息经镜像获取，必须直连取校验清单。只有直连标签提供有效 SHA256 时才允许清单回退到镜像。镜像下载传输失败仅回退一次直连，摘要冲突或缺少直连校验依据即停止。直连模式不得使用镜像。不得把摘要校验写成签名验证。

```sh
"$ctl" verify-release tools/portctl/profiles/c8.json "$RELEASE_DIR" "$TRUSTED_PEM"
```

回退时撤销本次受管改动、恢复匹配版本的引擎、服务、依赖和前端，核对管理地址、LuCI、拨号、路由及原有业务。未经明确授权不得上线、刷写、发版或操作用户配置。

## 短信编辑器

使用 Playwright 运行 python tools/test-sms-editor.py，只使用本地模拟数据。桌面端从 768 px 起使用模态框，窄屏使用原详情页。调整窗口宽度时保留草稿。确认发送前不得调用发送接口，取消或失败后保留正文，成功后检查发件箱。适配器仍须按实际能力开放收发与转发。模拟回归不能替代经授权的实卡收发及转发到达验证。

## 隔离回归与设备验收的边界

按 [隔离 OpenWrt 回归](../companion/README.md#隔离-openwrt-回归) 分开记录 Linux 的 disk_restart 和来宾的四项测试。默认 cargo test 跳过这些用例。确认每个测试名和通过数，零用例退出不计通过。

在隔离来宾用 ubus session 登录后检查 sios 的 capabilities、overview、system_time、device_identity、wired、wireless 和 logout。检查响应中的 ok 和 data，不能只检查进程退出码。无 WAN 时 capabilities 应排除 wired，直接调用应报 unavailable。双口存在 network.interface.wan 时应返回真实状态。无 AP 时不得声明无线频段。注销后用原会话调用 overview 必须失败。不要保存令牌。

记录模拟的无线能力。虚拟机不能证明真实无线连接、短信投递、PPE 计量、多 WAN 分流或基带定时锁定生效。继续按 [适配回归](ADAPTER-REGRESSION.md) 和目标设备要求分别验收。
