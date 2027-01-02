# Sios 1.1.7 · 光影猫一代

没有现成机型实现时先走 [从原厂源码接入](FIRST-PORT.md)。隔离已有机型代码，单独记录已接通的链路和未验证项。

适用于 Photonicat 1（ariaboard,photonicat，RK3568）与 SWRT 2.3。设备接入、前端和电池 API 见 [通用指南](DEVICE-PORT.md)。本仓库提供适配代码与测试，不包含 SWRT 底包、完整事务引擎、QModem 外部源码及工具链。整机镜像保留底包机型元数据，属于本地测试构建，未经上游签名。

<a id="first-run"></a>
## 从干净仓库做一次离线接入

目标是复现光影猫一代现有实现。只需要 Sios 私有仓库和开发环境。以下步骤不读在线设备、不写无线配置、不编译整机。不要从其他设备复制网页或借用未记录的本地构建目录。

### 1. 确认起点

在 Linux 或 WSL 的 Linux 文件系统中使用全新 main，保留已有工作区。按 [主机环境](PORTING.md) 安装依赖，包括 jq、Rust 和目标标准库。首次需要下载 Cargo 依赖。以下命令在仓库根目录、同一个 Bash 终端执行。

```bash
set -e
git status -sb
git rev-parse HEAD
git ls-remote origin refs/heads/main
[ ! -f "$HOME/.cargo/env" ] || . "$HOME/.cargo/env"
target=aarch64-unknown-linux-musl
rustup target add "$target"
mkdir -p out
work=$(mktemp -d "$PWD/out/pcat.XXXXXXXX")
echo "$work"
python3 tools/verify-port.py "$target" "$work/image" --swrt --preflight
```

确认本地与远端哈希一致。预检会检查本机依赖，不会写入暂存目录。若全程在 Linux 验收浏览器，先安装 Python Playwright 和 Chromium，在预检和正式验证两处都加 `--ui`。浏览器在 Windows 时按第 3 步分开验收。暂存默认使用 rust-lld，保留显式提供的目标链接器。

### 2. 先确认差异再验证

逐项查接口。以下以 USB 上联为例。首次接触项目时可先做一次 `python3 tools/try-port.py wireless`，它只在临时目录演示单频适配。

```bash
python3 tools/catalog.py --exact usb_tether
python3 tools/catalog.py --exact config_submit/usb_tether
python3 tools/catalog.py --exact config_status
python3 tools/port-plan.py --swrt hardware_status hardware_save usb_tether --output "$work/usb.md"
python3 tools/verify-port.py "$target" "$work/image" --swrt
python3 tools/port-plan.py --swrt --from-stage "$work/image" --output "$work/review.md"
```

检查 [设备声明](../adapters/swrt/device.json)。程序从 SWRT 原生实现注册接口。清单展示暂存角色和编译时允许的配置事务，仍需按具体账号和硬件核对会话。若只检查部分功能，在 `--from-stage` 后指定目录及方法名。不要把示例值当成设备读数。复验时换一个全新 work，失败的输出留作诊断。

| 复核对象 | 至少检查的一条反例 | 独立回读 |
| --- | --- | --- |
| LAN 管理和网口 | WAN 无网线时保持固定 LAN 可管理，禁用自动改 LAN 地址 | Sios 主地址、LuCI 8080、wired 和实际路由 |
| 频段 | 关闭再开启、没有外置卡、驱动不支持目标频宽 | wireless 与 wifi_radios，核对另一频段未变 |
| 电池 | 缺失、只读、旧修订和失效校准 | hardware_status.power 与顶部图标 |
| 内置模组 | 禁止 USB 外设逻辑选择拨号实例，区分 CQI 和真实 QoS | cellular、实例绑定、拨号进程和连接时长 |
| USB 和多线 | 外设拔除、优先级保存、链路失效与恢复 | usb_tether、multiwan、aggregation、路由及新连接分布 |
| 短信与转发 | 换卡与重启、读取和发送权限分别核对 | 按小程序文档验证邮箱身份、落盘及转发结果，未授权不发短信 |

### 3. 验收暂存页面

同机安装可用 `python3 -m venv .venv`，激活后运行 `python3 -m pip install playwright` 和 `python3 -m playwright install chromium`。补齐浏览器系统依赖和中文字体后再加 `--ui`。如已通过不带 UI 的验证，直接运行 `python3 tools/check-port-ui.py "$work/image"`。

WSL 中无浏览器时，用 `wslpath -w "$work/image/www-sios"` 得到 Windows 路径。在同一版本源码的 Windows 根目录运行以下 PowerShell 命令。将路径替换为上一步输出，也可复制整个 www-sios 到新目录。不要只复制 JS 或把开发服务器当作暂存包。

```powershell
$env:PYTHONUTF8 = '1'
$env:SIOS_BROWSER = 'msedge'
python tools/check-port-ui.py '完整的 www-sios 路径'
```

Windows 的 Python 同样需要 Playwright。最终应分别看到 `Verified offline staging only` 和 `PASS staged interface, simulated data only`。只看到前者就把浏览器验收标为未验证。页面用模拟设备，不能证明真实驱动、射频、短信、双线或升级可用。按 [AI 验收边界](AI-PORT.md) 填写记录。到此即可结束离线任务。

## 安装与回退

先备份配置和用户数据，准备同机型、同根文件系统的恢复镜像。拔掉外接 USB 设备，使用稳定电源和固定 LAN 口。检查 /proc/mounts。若 /rom 为 squashfs，选 squashfs 包。仅当根文件系统直接使用 ext4 时选 ext4 包。通过系统更新的本地上传功能选择原始 .img.gz，核对校验和，测试新默认值时不保留设置。验证不通过时停止，不绕过机型或文件系统检查。

默认管理入口为局域网网关，LuCI 保留在 8080。进入后先设置管理员密码、无线密码，再核对 WAN 隔离。出厂热点为 Sios-Photonicat1-2.4G 与 Sios-Photonicat1-5G，两个出厂热点均开放，无需密码即可连接。首次配置时请分别设置密码。双频合一默认名为 Sios-Photonicat1。升级保留配置可能继续使用旧名称、APN 或网络策略。回退整机时使用同文件系统的原版 SWRT 和对应版本的备份。

## 机型差异

设备树根节点的 model 为 Photonicat-1。compatible 保持 ariaboard,photonicat 和 rockchip,rk3568。更新前的平台目录需要按下文重新构建，不能复用旧 FIT。打包时校验 DTB 摘要，启动后分别核对 /tmp/sysinfo/model 和 /tmp/sysinfo/board_name。

首页累计流量和蜂窝限额共用 sios-ports 启动的 swrt-traffic 账本，统计唯一归属的 QModem 数据接口。实时速率随当前上联变化。多线时累计值不包含有线和 USB 上联。核对 overview.system.traffic 和 cellular.quota.usage 的采样时差、分项与总量。不要混入小程序单独的总量计数。

* 仅原 WAN 口支持固定 WAN、固定 LAN 与 WAN/LAN 自适应（DHCP）。固定 LAN 不参与自适应。IPTV 或 VLAN 专用配置另行确认。
* QModem 管理 RM550V-GL 的拨号和恢复。自动模式从当前会话选择 APN，保留用户主动关闭拨号的状态。QCAINFO 的已配置副载波和活跃副载波分开显示。邻区与会话 QoS 没有返回记录时不构造数值。
* RM550V-GL 的 NR 测量由原有 QModem 监控循环在数据线路健康后检查一次。仅当前实例持有 AT 口、允许拨号、未暂停且查询明确返回关闭时，才通过原有串行通道发送一次 `AT+QNWCFG="nr5g_meas_info",1`。超时不重放，启动和重拨不依赖测量结果。可在该实例设置 `sios_nr_measurements=0` 禁止自动开启。这不会清除已保存的模组设置。若原值为 0，回退时先禁止自动开启，再经同一实例发送 `AT+QNWCFG="nr5g_meas_info",0` 并查询确认。
* Sios 采样路径只读。保留 QENG 邻区，同时读取 `AT+QNWCFG="nr5g_meas_info"`，按制式、频点和 PCI 排除主副载波及重复项。空记录、关闭、读失败和过期分别处理。通过 overview 和 cellular 的 radio.neighborState、neighbors 回读。
* 光影猫签约卡片的 QCI 是显示别名，点开数字可查看字段来源。优先使用当前实例 `qmodem.network_info` 十秒缓存里的 `CQI DL`（`radio.qmodemCqiDl`），无新缓存时复用同源的 `subscription.cqiDl`。不读 CQI UL，不额外发 AT，不把别名写入 `sessionQos`。无有效别名时可显示真实 QCI，缺失显示「—」。5QI 保留在接口里。
* LTE 使用 CGEQOSRDP，5G SA 另查 C5GQOSRDP，按 CGCONTRDP 的非 IMS 数据会话绑定。cellular.radio.sessionQos 区分 qci 与 fiveQi。qosState 为 unsupported 时说明该查询被拒绝，不能据此推断运营商没有分配 QoS。不可把 AMBR 限速、单位编码、CQI 或 QFI 当作 5QI。
* RM55x 的 NR 副载波按 `QCAINFO` 读取上行配置标记、上行带宽码和上行信道。标记为 0 且后两项为短横线时显示未配置。已配置但未激活的副载波只参与已配置带宽统计。主载波未返回上行宽度时禁止照抄下行或把签约 Mbps 当成 MHz。邻区只合并同制式、同信道、同 PCI 的测量，不借用服务小区 SINR。
* RM550V-GL 的 QModem 拨通后才申请 QoS 客户端。原生 qmi_wwan 校验 cdc-wdm 与网卡指向同一 USB 接口，从 bInterfaceNumber 读取端点号，无复用时省略 Mux ID。QMAP 必须有驱动提供的有效映射。沿用 CM 控制口，不另开设备，不修改 WDS 数据会话。
* 查询主流 0 的 GET_QOS_INFO，独立处理事务号和回包，补充订阅主流事件。只采信方向匹配的有效字段。5G SA 读 fiveQi，LTE 和 NSA 读 qci。通过有 cellular 读取权限的会话核对 radio.sessionQos.source、ageMs、stale。优先使用 AT，QMI-QOS 的记录位于 /var/run/qmodem/<实例>_dir/sios-qos，代次不符、进程退出、断开或满 60 秒即失效。未上报不填默认值。
* `cellular.radio.qosState` 在主流查询成功但没有有效等级时返回 `qmiEmpty`，此时 `sessionQos` 仍为空。仅有结果 TLV 0x02 的成功应答属于此类。不能据此判断其他制式、其他流或所有固件均不支持。超时、查询失败、格式异常、流未激活及绑定失败分别为 `qmiTimeout`、`qmiError`、`qmiUnparsed`、`qmiInactive`、`qmiUnbound`。状态和数值使用相同的会话及有效期检查。页面刷新只读缓存，不触发新 QMI 查询。回退时同时恢复对应的 web/cellular-signal.js。
* 核对拨号日志 Sios QoS 的 bind OK、0x2b 绑定、0x33 查询及 0x2f 订阅错误。primary status 0 表示无等级，1 为 LTE，2 为 NR，3 为两者，负值表示校验失败或流未激活。回退需配套恢复上一版 CM 与 Sios 后端。邻区开关按上文单独恢复。
* 固件升级沿用网关地址时，入口脚本和相对导入的全部模块必须使用相同的内容版本目录。验收时保留上一版浏览器缓存，检查普通刷新和强制刷新后的登录页及概览。不要单独替换根目录 hardware.js 或复用旧版模块目录。
* USB 仅提供主机、外设、硬盘保活和外接网卡上联。内置 QModem 总线不参与。信令解析未接入。
* 关闭电池功能见 [电池可选接口](DEVICE-PORT.md#电池可选接口)。Sios 版本、底包版本、wlmb-server 和事务引擎各自独立版本管理。

### 蜂窝出口恢复

* 由原生多线服务按蜂窝网卡和路由标记探测 IPv4。两个 ICMP 目标均失败才复核 TCP（119.29.29.29 和 1.0.0.1 的 443 端口，仅连接）。任一成功即有连通证据。只有四项都超时才累计失联。工具错误、缺少路由、拒绝连接和旧状态不作为重拨依据。
* QModem 的 CM 循环每约 10 秒核对 netifd 和 /tmp/sios-multiwan.json 的 interfaces[接口名].cell_probe。只接受同网卡、同源地址、15 秒内的新样本。持续离线 12 次后再次确认实例、端口、拨号开关和暂停状态，由原拨号进程重建数据连接。持续故障时阈值升至 90 次，连续成功 3 次后恢复为 12。不要另起守护程序、切换 APN 或重置 USB。
* 仅用于受监测的 CM 路由模式 IPv4。IPv6 单栈、桥接、单纯 DNS 故障及 AT 专用拨号不由该判断处理。若上游持续屏蔽全部目标，仍可能误判。用 tools/check-swrt-recovery.py 在隔离 ARM64 根目录复测。真机需另行授权，保留可用 WAN，分别验证蜂窝单独失联、短时丢包、停拨和恢复，并检查 QModem 实例唯一、蜂窝出口回读、备份回切和聚合新连接。
* 回退时一并恢复上版多线引擎与拨号脚本，保留原 QModem 配置。旧状态没有 cell_probe 时不触发此恢复。

## USB 主机模式

外口固定主机。通过 hardware_status 读取，usb_tether 设置上联，hardware_save 仅允许受支持的分区。禁止通过 USB-A 直连另一台主机。

USB 上联使用 web/hardware.js 的工作模式、线路策略和上联协议。不要新增独立的网卡选择页。读取 hardware_status 和 usb_tether，提交 config_submit 的 usb_tether 任务，带上后者的 revision。启用时提交 enabled、policy（backup/direct/aggregate）和 protocol（auto/ncm/ecm/rndis/eem/ethernet），停用仅提交 enabled=false。设备端按外部控制器和驱动筛选唯一匹配项。聚合使用当前主线路和 USB 上联，保存后核对 config_status 和 usb_tether。运行 python3 tools/check-swrt-uplink.py 检查保存和重新加载。

## 功能与回读

外层 Sios 检查会话与方法 ACL。配置任务还须有来源方法权限、config_submit 和 config_status 权限、当前 revision 和唯一任务 ID。下表列出设备端适配路径。没有满足依赖的功能可能不可见。设备没有回读证据时不应当认定生效。

| 功能 | 读取 | 写入或 kind | 权限与回读 | 测试证据、待验证及回退 |
|---|---|---|---|---|
| 顶栏电量、设置中的光影猫管理 | overview、hardware_status | hardware_save | 硬件读写权限，确认并比较版本、容量和校准值。回读策略、时间、容量或满电基准 | 模拟手动、车载 UPS、每日定时、容量、校准与重置，含丢失写入、缺字段、拒绝权限。待测 MCU、实际充放电和关机，回退时恢复原策略 |
| WAN/LAN 工作方式 | wired、overview | port、wan | 检查任务权限及版本，回读网桥成员、WAN 与 WAN6 自动启动及运行角色 | 模拟 DHCP、无上游回退和应用失败，待真机拔插。恢复固定 WAN |
| USB 3.0 主机、共享上网 | hardware_status、usb_tether | usb_tether | 读取 sysfs 协商速度，依赖热插拔及对应网卡驱动 | 模拟页面。未测实物速率和热插拔，可关闭共享 |
| 蜂窝拨号、载波、驻网与锁定 | modems、cellular、panel_read | modem_action、modem_profile 任务、panel_control | 拨号需 modem_profile 授权。检查配置与拨号代次、接口地址。驻网先准备、确认、执行一次和回读。自定义 AT 写默认关 | 模拟首次设置、用户关闭、异型号隔离、raw-IP、双 n78 载波。待测入网、重启和实际双载波，恢复原 APN 和驻网策略 |
| 流量与日月限额 | cellular.quota | cellular_quota_save | 仅单个归属明确的 QModem 数据接口，核对限额配置和流量采样，换卡继续累计 | 测试 IPv4 与 IPv6 同一网卡、归属冲突、计量与月结。待测 netifd 暂停和恢复。设为 0 解除 |
| 网络备份与聚合 | multiwan、aggregation | 同名 kind | [原生 IPv4 策略](NATIVE-MULTIWAN.md)依赖有线、QModem 成员和健康状态 | 新平台需按 SHA256SUMS 补充 iputils-20250605.tar.gz 并重建。待测双线上网、切换和流量分配。可恢复优先级策略 |
| Wi-Fi、访客、中继、LAN、IPv6、DNS、防火墙、终端、组播、加速 | wireless、guest、repeater、lan、ipv6、dns、firewall、client_access、multicast、flow_acceleration 等 | 可用 kind 和终端操作 | 事务程序检查 UCI 和运行态，依赖板载无线与相关服务 | 检查注册及 ACL，未完成各服务端到端写入。逐项撤销或恢复备份 |
| 短信 | sms_list、sms_forward_settings | sms_send、sms_delete、sms_forward_configure | 双层面板权限，发送和删除绑定本次确认。转发依赖服务、凭据与网络 | 模拟收取、删除、发送、转发和失败路径。无真短信。已发送、已删除无法撤销。关闭转发可停止后续尝试 |
| 账号、诊断、时间、日志、重启、通知、助手、软件和插件、备份、更新 | 各状态方法 | 各操作方法或配置任务 | 会话权限、依赖和各方法的确认检查 | 检查注册与打包，未实测应用安装、恢复、云服务或升级。回退前先保留原版备份 |
| 整机 AP 模式 | network_mode | access_point | 三项配置权限，核对管理地址、桥 MAC、上联及原配置恢复记录 | 模拟切换和恢复、私网地址跟随、拒绝未知 DHCP。待实测重连。需可信上游和备用管理，切回路由模式恢复 |
| 电视专口、交换 VLAN | iptv、lan_vlan | 同名 kind | 固定口且有主 Wi-Fi 管理才开启，核对桥成员、标签及 WAN 状态 | 模拟配置往返、冲突和越界。IPTV 占用唯一 LAN，交换 VLAN 占用双口并暂停有线 WAN。未实测转发与电视播放，关闭恢复 |
| 飞行模式、只读 AT | mobile_network_status、cellular | mobile_network_save 的 flight 操作、modem_at 六个固定查询 | 飞行模式还需 modem_action，读取后验证同会话、唯一 RM550V-GL 或同系列实例、端口和 CFUN。AT 需 panel_control | 模拟回执丢失、串会话拒绝、挂断与恢复、保留手动关闭。未测实物射频，退出飞行模式后检查是否需重新拨号 |
| USB 硬盘保活 | hardware_status.disk | hardware_save 的 disk 分区 | 需要硬件读写权限，按稳定标识选择，核对版本、间隔、设备列表与进程状态 | 模拟读取、配置、重复和失效标识。待测实际 1 MiB 直接读取与耗电，关闭保活恢复 |
| DDNS、UPnP、队列和 VPN | ddns、upnp、sqm、wireguard | 同名 kind | 三项配置权限，分别检查 DuckDNS IPv4 配置、miniupnpd 规则、CAKE 队列和隧道接口 | 编译、动态加载及依赖路径检查。服务配置默认关闭，SQM 前先关流量卸载。未测公网更新、端口映射、整形和握手。禁用并恢复原策略 |
| 插件页与本地 APK | plugins_list、packages_status | 受控插件 CGI、软件包上传 CGI、packages_action | 分别验证 plugins_list 和 packages_action 权限，轮询软件包任务 | QEMU 拒绝无会话请求，未实测登录后安装。仅安装可信包，事前备份，按包卸载或回退 |
| 本地系统升级 | ota_status | 固件上传 CGI、ota 的 discard 和 install | 验证 ota 和 ota_status，检查机型、当前文件系统、SHA256、平台验证结果，安装前再次校验 | 通过 fwtool 与文件系统类型检查，模拟平台拒绝、接受和清理。未执行安装。暂存可移除，刷写后按整机回退 |

## 构建与验证

系统标识、LuCI 固件版本和默认产物名统一从 Cargo.toml 的 package.version 读取。可通过 SWRT_BASE_DIR 指定包含两种 SWRT 基础镜像的绝对目录，仍须通过来源与哈希核验。

光影猫的 [设备声明](../adapters/swrt/device.json) 将 USB 限制在 `uplink`。使用 `python3 tools/verify-port.py aarch64-unknown-linux-musl 新目录 --swrt --ui` 验证暂存包和模拟页面。此步骤不生成 OTA。

对生成的 QModem 源码执行 `bash tools/check-swrt-qos.sh "$WORK/cm-src"`，其中 WORK 为构建目录。脚本使用宿主机 GCC 和内存文件，验证延迟、错误服务、失效缓存及等待中的 WDS 请求。另用 `qemu-aarch64-static "$WORK/cm-src/test-session"` 验证 ARM64 会话测试。模拟数据不能证明运营商实际下发了 QCI 或 5QI。

先按 [通用步骤](DEVICE-PORT.md) 做离线验证。以下命令在 Linux 或 WSL 运行，环境变量须指向有权使用的本地源码和构建输入。使用 rustup 的 aarch64-unknown-linux-musl 目标、OpenWrt AArch64 工具链、fwtool、json-c 开发文件、离线 Rust 缓存、rsync、jq、debugfs、e2fsck、gzip、squashfs-tools 和 Python 3.11 以上。

| 环境变量 | 输入 |
| --- | --- |
| STAGING_DIR | OpenWrt staging_dir，含工具链和 host/bin/fwtool |
| SIOS_ENGINE | 兼容的 Sios 1.1.5 事务源码目录，包含 src、router、Cargo.toml 与 Cargo.lock |
| QMODEM_CM_SRC | QModem/application/quectel_CM_5G_M/src，构建时核对 QMIThread.c 哈希 |
| SWRT_PLATFORM | 匹配的内核、设备树、模块和附加服务输出目录 |
| SWRT_FS | squashfs 或 ext4，必须匹配目标 |

### 设备识别、采样和升级检查

- 默认保留 DHCP、ARP 和无线关联识别。底包缺少 UFP 或 mDNS 时跳过对应辅助查询，设备名称和类别可能不完整。要启用完整识别，按 `adapters/native-clients/openwrt.config` 在同一源码版本构建依赖，将 `SIOS_CLIENT_ROOT` 指向可信的目标根目录绝对路径。需要原始 etc/openwrt_release，发行版、版本、修订、平台与架构均要匹配。构建仅从白名单导入依赖，核对 ELF 与动态库，不导入用户配置。组装后按 photonicat.json 审计，真机还要检查服务、LAN 范围和指纹回读。基础模式不得宣称完整通过该 profile。
- 组装脚本为匹配的拨号脚本安装 `/etc/sios/qmodem-sample-v1`。小程序采集器复用 QModem 的 generation 和 backend.json，提供 data_device 时一并校验 ifindex。代次不一致、已声明的接口消失或飞行模式恢复中推迟采集。没有协议标记时，普通 USB 串口可用系统设备路径、枚举号与同一 USB 设备下的网卡索引集合判断变更。缺少枚举信息时沿用原路径。该判断不能确定板内以太网归属，也不保证覆盖 MHI。无需额外 AT 查询，不接管拨号。回归同一串口重新枚举、代次变更、暂停与恢复，并单独核对短信通道。
- 用 `python3 tools/check-swrt-fetch.py "$ORIGINAL_ROOTFS"` 离线验证 SWRT 原脚本转换和模拟断网。加速模式的信任条件见 [AI 验收](AI-ACCEPTANCE.md)。本地上传另跑 check-swrt-upload.py，线上下载与真机安装需分别验证。
- 回退时成套恢复旧版采集程序、标记、拨号脚本、辅助服务、升级程序及前端。确认用户配置、蜂窝会话与管理入口，禁止单独替换运行中的拨号进程。

### 整机输入与来源

只有需要整机镜像时才做以下步骤。使用 [光影猫公开仓库的固定提交](https://github.com/SlAlot/Sios-Photonicat1/tree/405e1c6c00e8c13166865c9ae30bc75243f5b0b2) 提供事务引擎、QModem 源和板级脚本。保留当前私有仓库中的核心、页面和适配器。用全新目录检出依赖，在 Sios 私有仓库根目录执行。

```bash
deps=$(mktemp -d "$HOME/sios-deps.XXXXXXXX")
git clone --no-checkout https://github.com/SlAlot/Sios-Photonicat1.git "$deps/board"
git -C "$deps/board" checkout --detach 405e1c6c00e8c13166865c9ae30bc75243f5b0b2
export SWRT_FIRMWARE="$deps/board"
export SIOS_ENGINE="$SWRT_FIRMWARE/Sios/engine"
export QMODEM_CM_SRC="$SWRT_FIRMWARE/Sios/qmodem/quectel_CM_5G_M/src"
```

另行提供 OpenWrt 的 STAGING_DIR 和匹配的平台目录 SWRT_PLATFORM，均用绝对路径并 export。首次准备平台时，ARCHIVES 指向含 [全部固定归档](../tools/swrt-platform/SHA256SUMS) 的目录，SWRT_PLATFORM 指向 Linux 文件系统上的新目录。已有匹配平台时跳过平台构建。整机脚本使用离线 Cargo 缓存，需提前准备主仓库、事务引擎和 companion/backend 的锁定依赖。

先核实目标文件系统并显式 export SWRT_FS。下载 [SWRT 2.3 原始底包](https://github.com/SlAlot/Sios-Photonicat1/releases/tag/v2.3) 中与其匹配的压缩文件，存入 `out/swrt-base/immortalwrt-photonicat-1-$SWRT_FS-sysupgrade-2.3.img.gz`。不得改名混用两种文件系统。原始底包和 QMIThread.c 使用 [固定摘要](../adapters/swrt/swrt_inputs.py) 校验。

```bash
# 仅首次构建或平台源发生变化时执行
bash tools/swrt-platform/build.sh "$SWRT_FIRMWARE" "$ARCHIVES" "$SWRT_PLATFORM"
# 已有平台从这里开始。一次列出缺失项，不生成镜像
python3 tools/check-swrt-inputs.py
# 仅在任务包含整机打包时执行
bash tools/build-swrt.sh
(cd out && sha256sum -c "Sios-1.1.7-Photonicat1-$SWRT_FS-sysupgrade.img.gz.sha256")
```

记录脚本输出的 Build directory 为 WORK，供上面的 CM 测试使用。输入检查不能证明离线缓存完整或平台兼容。缺少外部材料时交付已完成的离线结果，列出未验证的整机步骤，不复用个人目录中的旧产物。

用新镜像解出的根目录作为 ROOTFS，使用 qemu-aarch64-static、Node.js 和隔离网络命名空间检查驱动和脚本。聚合测试要求宿主机支持 nft、ip-full 和 dummy 网络设备。ENGINE_WORK 为生成的事务引擎目录，使用构建时相同的 SIOS_USB_HOST_BOARD 环境变量。硬件验收须另外验证 USB 供电、重启、真实换卡、真实双线流量、Wi-Fi 与恢复入口。

```sh
python3 tools/check-swrt-usb.py "$ROOTFS" "$(command -v qemu-aarch64-static)"
python3 tools/check-swrt-dial.py "$ROOTFS" "$(command -v qemu-aarch64-static)" --final
python3 tools/check-swrt-recovery.py "$ROOTFS" "$(command -v qemu-aarch64-static)"
node tools/check-swrt-carriers.cjs "$ROOTFS"
python3 tools/check-native-multiwan.py "$ROOTFS"
bash tools/check-swrt-mwan.sh "$ENGINE_WORK"
```

### 光影猫无线首启与换卡

首次刷入或恢复出厂后，等板载 SDIO 驱动加载完成，sios-wifi-factory 仅对和出厂模板逐字节相同、没有待提交修改的无线配置执行分配。按设备路径和实际 AP 信道选择，不根据 phy 编号或网卡型号猜测。板载优先 2.4 GHz，外置优先 5 GHz，默认采用可用的 80 MHz 或 20 MHz。仅外置 2.4 GHz 可用时，若板载允许 5 GHz，可互换职责。仅有板载时保留单个 2.4 GHz 热点。开机后新增的网卡不会自动创建开放热点。更换网卡时先备份配置，已有网络不会被自动迁移。

保留配置升级会保留已有分配。验收时比对 iw dev、iw reg get、iw phy 的 AP 模式和各子信道、Sios wifi_radios 与 logread 中的 sios-wifi。HE160 需驱动支持且连续八个子信道可用，不强开 no IR 或禁用信道。构建平台时核对 wifi/.config 中的区域提示选项和 photonicat-host.sha256 内的 ath11k.ko。使用 tools/check-swrt-network.py 执行离线回归。恢复出厂将清除用户配置，切勿自动执行。

### 准备完整客户端识别组件

使用可信、同版本的 OpenWrt 构建树和未修改的解包根目录。先按 adapters/native-clients/openwrt.config 检查 UFP、udhcpsnoop、umdns、unetmsg、ucode-mod-socket 与 ucode-mod-struct。缺少配方时先在独立构建树准备对应版本 feeds，补齐配置并运行 make defconfig，复核最终选项。离线组装前缓存工具依赖，基础模式同样会校验暂存目录。

```sh
cargo fetch --locked --manifest-path tools/portctl/Cargo.toml
python3 tools/prepare-client-services.py "$TREE" "$ORIGINAL_ROOTFS" "$NEW_CLIENT_ROOT"
export SIOS_CLIENT_ROOT="$(realpath "$NEW_CLIENT_ROOT")"
```

NEW_CLIENT_ROOT 必须是根目录外的新路径。默认只收集已构建的包，要求唯一匹配的 base-files 和各组件的 ipkg 目录。需要构建时在 Python 命令末尾显式加 --compile，使用 make -j2 构建指定包及其依赖。工具不更新 feeds、不生成整机固件。收集失败必须停止，修复后在新目录重试，禁止混用其他设备二进制文件。基础模式应取消设置 SIOS_CLIENT_ROOT，并明确记录完整识别尚未验收。

## 光影猫一代本地集成测试 · 960a292

基线为 Sios main 960a292 与设备本地提交 3bfd0ca。沿用设备仓库内的 engine 与 qmodem。未更新线上版本或发布源。此目录包含私有主线内容，发布前须复核授权和差异。

### 本轮同步与验收

通用流程见 [跨设备适配与回归检查](ADAPTER-REGRESSION.md)。下表针对光影猫，所有读写均须具备对应的登录会话权限。

| 功能与读取 | 写入与权限 | 回读和回退 |
| --- | --- | --- |
| 首页 overview.system.traffic 和 rates | 仅 client_access 授权时展示。只读，套餐仍走独立的蜂窝账本 | 按 ifindex 去重，PPPoE 不另计下层网口。切换出口时保留连续接口增量，读数不全时不显示速率。旧账本沿用已知蜂窝量，无法补算升级前的其他出口。旧程序可读取顶层蜂窝字段。 |
| 无线 wireless、wifi_radios | config_submit 的 wifi 或 wifi_power，合一沿用面板准备与确认流程。只回传 has_key | 核对 config_status、两频段及 wifi_pairing_status。显式分开的主网即使同名也不能联动。未标记的旧配置保留原识别方式。恢复前保存原配置，跨版本回退用升级前的备份。 |
| 升级 ota_status | 状态核对只读。安装仍需原有授权、镜像校验和确认 | 先验证文件 SHA256 和平台，再读 fwtool 的 imageId。镜像标识由底包、启动区、文件系统和覆盖内容生成，与下载文件 SHA256 分开。重连后比较 bootId、imageId 和 release.imageId，同版本缺证据时保留未知状态，禁止自动重试安装。 |
| 短信与通知 | 沿用 sms_list、sms_send 等已有授权，测试不得真实发送 | 桌面编辑对话框与移动草稿跨尺寸切换，不加载旧时间线。核对 SIM 尾部填充、网口首次采样和抖动。 |
| [定时锁频和锁小区](ADAPTER-REGRESSION.md#定时锁频与锁小区) | 通过 `panel_read.lock_status` 读取，`panel_control.lock_schedule_save` 保存。要求 `cellular` 和两项面板权限 | 由原会话查询 `control_result`，再强制读取 `lockSchedule`。停用任务后按需手动恢复自动选网。 |

### 光影猫的定时锁定

在蜂窝网络原生锁定工具中使用「定时锁定」。沿用 Sios 每周规则，每个模组最多 16 条。恢复自动选网占一条，跨午夜顺延到次日。按路由器本地时间执行，保存不会立即锁定，错过的分钟不追补。修改或删除锁定任务时，请同时核对独立的恢复任务。解除当前限制需要使用手动解锁。

- 只有共享且可写的 QModem 通道、受支持的锁定协议和有效回读才显示编辑器。构建时需同时包含 `/etc/sios/lock-schedule-v1`、新面板程序、事务引擎和 rpcd ACL。服务启动后通过 `/var/run/wlmb-server/lock-schedule.ready` 声明执行器可用。无任务时不会轮询模组。不要为增加型号而在执行器里加入型号判断、固定 AT 口或拨号命令。
- 周期任务复用手动锁定的能力表、操作校验、串行通道和写后回读。计划按 QModem 配置标识、型号、端口及可用的总线位置和序列号区分。执行前复核实例和接口所有者。更换模组或变更端口后应重新核对任务。同型号同端口且无可区分序列号的硬件可能共用计划。
- 仅使用已确认归属的 DHCP、QModem 运行时、具有默认路由的静态接口或单栈 DHCPv6 接口。线路建立中、端口占用、身份变化时跳过。离线且非连接中允许解除限制。不会重启、主动重拨、修改 APN、切换 USB 或补发未确认的写入。锁定本身可能改变驻网，选错目标可能持续断网。回读一致只表示模组报告的配置一致。
- 计划与执行记录保存在 `/etc/wlmb-server/lock-schedule.json`，目录 0700，文件 0600。写入后读回，执行前保存去重标记。通过 `/lib/upgrade/keep.d/sios-lock-schedule` 纳入 OpenWrt 文件备份及保留配置升级。清空配置升级前请另存备份。
- 在「系统 → 配置备份」下载 Sios 设置。核对备份结果中有「定时锁频与锁小区」。本机执行器就绪并具备定时锁定权限时，非空计划会写入版本 1 的可选字段 `settings.lock_schedule`。键是模组绑定摘要，值是按周执行的规则列表，含启停状态、日期、时间、锁频、锁小区或恢复自动。该字段不含串口原文、SIM 信息、去重标记或执行结果。其他备份项目仍可能包含密码和令牌，请妥善保管。
- 恢复前保留当前备份，确认设备、原模组接入位置、时区和本地时间。在预览中核对模组数、任务总数和启用数。只覆盖备份中匹配的模组，旧备份缺少该字段会保留现有计划。空列表不可用来清空计划，删除请使用定时锁定编辑器。绑定不匹配、权限不足、规则冲突、目标不受支持或计划已被修改时先解决提示，再重新检查。
- 计划恢复本身不改拨号配置，不立即执行或解锁，不补跑当前或错过的分钟。到点才核验实际能力、拨号和共享通道状态。整份备份中的其他网络设置仍可能造成短时断网。通过 `config_status` 确认后，在蜂窝网络的定时锁定中重新读取。结果未确认时先核对实际计划及其他已列设置，切勿重复提交。需要回退时恢复操作前的备份。原先没有任务的模组须单独删除新增计划。
- 验收时分别检查能力隐藏、直接 RPC 拒绝、旧版本冲突、跨会话隔离、掉线恢复、执行超时及重启去重。独立测试机应保留有线管理通道，先记录手动锁定和拨号状态，测试后停用新增任务并恢复原锁定。回退源码时一并回退协议、面板、页面和适配器。

在 Sios 根目录执行以下离线检查。OUT 和 LAB 必须是未使用的路径。浏览器测试使用暂存静态文件和模拟接口。镜像测试使用原版底包的解包目录，不生成 OTA。

~~~bash
python3 tools/verify-port.py aarch64-unknown-linux-musl "$OUT" --swrt
python3 tools/check-adapter-lab.py "$LAB"
python3 tools/test-sms-editor.py "$OUT/www-sios"
python3 tools/test-lock-plan.py "$OUT/www-sios"
python3 tools/test-lock-backup.py "$OUT/www-sios"
cargo test --locked --manifest-path companion/backend/Cargo.toml --lib radio_controls::weekly
unshare -Ur cargo test --locked --manifest-path companion/backend/Cargo.toml --lib weekly_private_backup_roundtrip -- --ignored
python3 tools/test-swrt-image-id.py "$ORIGINAL_ROOTFS"
python3 tools/check-swrt-fetch.py "$ORIGINAL_ROOTFS"
~~~

源码回退须整体回退本轮提交，保持事务引擎、适配器、页面和升级脚本版本一致。上线前仍须在授权的测试机上验证多出口累计量与套餐隔离、断电恢复、双频切换、短信收发、QModem 连续性及实际升级回退。


- 通过 flow_acceleration 读取流表和 ethernet_offload。后者仅在打开加速页或刷新时调用 sios-gmac，以 ETHTOOL_GFEATURES 的 active 位读取两个 RK3568 GMAC 的收包校验、IPv4/IPv6 发包校验、TSO 和 TSO6。缺项保留未知。无网卡写入、无模组操作、无后台测量。驱动开启不证明某个连接命中。
- Linux 6.12.112 的 stmmac 不提供 TC_SETUP_FT。当前适配返回 hardware_flow_supported=false。禁止根据 UCI、流表 flags 或网速宣传硬件 NAT。只允许 off 和 software。须同时有读取、config_submit、config_status 和 flow_acceleration kind，携带 expected 与 revision，回读 running_mode。旧配置仅提示，用户提交前不写。SQM 开启时只允许关闭卸载。
- 新装默认软件流卸载与系统 packet steering。代理 RFS 只接管空表，排除 USB 设备。禁止移植 MTK 队列或写入固定 CPU 掩码。检查终端暂停、代理隧道及标记排除、双线恢复、QModem 会话、日月账本。在线切换前备份 firewall 和 network，保留有线管理。回退选择关闭流卸载，恢复原配置与匹配的引擎、fw4、启动服务或整机备份。
- 支持完整终端识别的第二种构建路径如下。仅对已核验的原版 SWRT 2.3 解包根目录使用。准备 tools/clients.sha256 中的 source、packages 和六个 OpenWrt 源码归档，文件名与散列须一致。STAGING_DIR 需要目标工具链、json-c 开发包和主机 ucode、uht、fs。只重建链接输入，固件继续使用原有共享库。用户配置不导入。DHCPSnoop 仅绑定底包 LAN 桥入口。检查 br-lan 的 tc 过滤器、SQM 共存和 mDNS 仅限 LAN。

~~~bash
export SIOS_ENGINE="$PWD/engine" QMODEM_CM_SRC="$PWD/qmodem/quectel_CM_5G_M/src"
bash tools/build-pcat-clients.sh "$ARCHIVES" "$ORIGINAL_ROOTFS" "$NEW_CLIENT_WORK"
export SIOS_CLIENT_ROOT="$NEW_CLIENT_WORK/payload"
SWRT_FS=squashfs bash tools/build-swrt.sh
# 解包最终镜像后核验
LC_ALL=C python3 tools/check-pcat-clients.py "$FINAL_ROOTFS"
python3 tools/check-native-platform.py "$FINAL_ROOTFS"
python3 tools/check-native-multiwan.py "$FINAL_ROOTFS"
~~~

离线覆盖 31 个事务类型清单、模拟浏览器、原生平台、最终文件与链接依赖。未验证真机路由、蜂窝连续性、吞吐、识别准确率、升级与回退。无硬件队列、主动驻网或信令解析。须单独验证后才可声明。

### RK3568 收包与分流验收

底包的 40-net-smp-affinity 已分配网口中断。保留原脚本，仅在系统启用分配、单接收队列、没有独立 NAPI 线程且能确认中断核时，让 RPS 优先选择另一个核心。多核亲和性、缺失读数沿用系统选择。CPU 离线时停止新分配，仍允许关闭并清空旧的 RPS 掩码。USB 总线不参与，系统重新加载时保留代理管理的 RFS 表。显式正值 steering_flows 接管 RFS 后，服务放弃原记录，不清零同值表。代理运行期间发现受管表被改动（含改为零）就放弃该表，退出时即使数值变回原值也不得清零。除代理 tun/utun 外，跳过无法确认物理来源的虚拟队列。原生系统的全核和关闭模式保持可用。

光影猫只允许包标记与连接标记均为零且不经过 tun/utun 的流进入直连流表。多线路按正常策略路由，保留已有连接的粘性，退出聚合或链路变化后须单独验证新连接。保留 0xa10000 至 0xa40000 四个精确标记（步长 0x10000），禁止其他插件复用。在 fw4 的 forward 链回读唯一的流表入口，核对双向隧道排除、两个零标记和暂停规则顺序。只有注释、掩码放宽或多出一条卸载规则时都不能确认保护，软件卸载写后校验失败走原事务回退。自定义代理设备须验证标记和接口排除。流量统计继续读取实际接口累计值。

在 WSL 执行以下测试，使用干净底包根目录、匹配的 STAGING_DIR 与生成的事务引擎。无需打包 OTA。

~~~bash
python3 tools/test-pcat-steering.py "$ORIGINAL_ROOTFS"
python3 tools/test-native-platform.py
bash tools/check-swrt-mwan.sh "$ENGINE_WORK"
~~~

前两项使用模拟 sysfs 和隔离网络，第三项验证真实 nft 规则在模拟网络的分配、主备和代理标记。均不证明硬件提速。真机需分开记录上下行、同一负载的 CPU 占用、软中断、丢包、接口与账本增量、代理出口、故障切回及蜂窝会话。硬件加速不得由软件命中推断。回退须同时恢复匹配版本的队列脚本、事务引擎、fw4 模板和模块加载表。
