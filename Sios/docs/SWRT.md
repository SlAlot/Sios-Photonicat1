# Sios 1.1.6 · 光影猫一代

适用于 Photonicat 1（ariaboard,photonicat，RK3568）与 SWRT 2.3。设备接入、前端和电池 API 见 [通用指南](DEVICE-PORT.md)。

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
| 网络备份与聚合 | multiwan、aggregation | 同名 kind | MWAN3 的 IPv4 策略依赖有线、QModem 成员和健康状态 | 检查了策略、热插拔和程序注册。待测双线上网、切换和流量分配。可恢复优先级策略 |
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

先按 [通用步骤](DEVICE-PORT.md) 做离线验证。以下命令在 Linux 或 WSL 运行，环境变量须指向有权使用的本地源码和构建输入。使用 rustup 的 aarch64-unknown-linux-musl 目标、OpenWrt AArch64 工具链、fwtool、json-c 开发文件、离线 Rust 缓存、rsync、jq、debugfs、e2fsck、gzip、squashfs-tools 和 Python 3.11 以上。

| 环境变量 | 输入 |
| --- | --- |
| STAGING_DIR | OpenWrt staging_dir，含工具链和 host/bin/fwtool |
| SIOS_ENGINE | 兼容的 Sios 1.1.5 事务源码目录，包含 src、router、Cargo.toml 与 Cargo.lock |
| QMODEM_CM_SRC | QModem/application/quectel_CM_5G_M/src，构建时核对 QMIThread.c 哈希 |
| SWRT_PLATFORM | 匹配的内核、设备树、模块和附加服务输出目录 |
| SWRT_FS | squashfs 或 ext4，必须匹配目标 |

底包放在 out/swrt-base/immortalwrt-photonicat-1-$SWRT_FS-sysupgrade-2.3.img.gz。适配器校验原始底包哈希。已有平台目录可以复用，首次构建应准备 SWRT 源码中的 firmware 目录和 [清单](../tools/swrt-platform/SHA256SUMS) 所列归档。平台输出目录必须新建在 Linux 文件系统上。

```sh
# 仅首次构建或平台源发生变化时执行
bash tools/swrt-platform/build.sh "$SWRT_FIRMWARE" "$ARCHIVES" "$SWRT_PLATFORM"
# 分别指定上表输入后执行。脚本不会覆盖旧输出
export SWRT_FS=squashfs
bash tools/build-swrt.sh
(cd out && sha256sum -c "Sios-1.1.6-Photonicat1-$SWRT_FS-sysupgrade.img.gz.sha256")
```

用新镜像解出的根目录作为 ROOTFS，使用 qemu-aarch64-static、Node.js 和隔离网络命名空间检查驱动和脚本。聚合测试要求宿主机支持 iptables-nft。硬件验收须另外验证 USB 供电、重启、真实换卡、真实双线流量、Wi-Fi 与恢复入口。

```sh
python3 tools/check-swrt-usb.py "$ROOTFS" "$(command -v qemu-aarch64-static)"
python3 tools/check-swrt-dial.py "$ROOTFS" "$(command -v qemu-aarch64-static)" --final
python3 tools/check-swrt-recovery.py "$ROOTFS" "$(command -v qemu-aarch64-static)"
node tools/check-swrt-carriers.cjs "$ROOTFS"
bash tools/check-swrt-mwan.sh "$ROOTFS"
```

### 光影猫无线首启与换卡

首次刷入或恢复出厂后，等板载 SDIO 驱动加载完成，sios-wifi-factory 仅对和出厂模板逐字节相同、没有待提交修改的无线配置执行分配。按设备路径和实际 AP 信道选择，不根据 phy 编号或网卡型号猜测。板载优先 2.4 GHz，外置优先 5 GHz，默认采用可用的 80 MHz 或 20 MHz。仅外置 2.4 GHz 可用时，若板载允许 5 GHz，可互换职责。仅有板载时保留单个 2.4 GHz 热点。开机后新增的网卡不会自动创建开放热点。更换网卡时先备份配置，已有网络不会被自动迁移。

保留配置升级会保留已有分配。验收时比对 iw dev、iw reg get、iw phy 的 AP 模式和各子信道、Sios wifi_radios 与 logread 中的 sios-wifi。HE160 需驱动支持且连续八个子信道可用，不强开 no IR 或禁用信道。构建平台时核对 wifi/.config 中的区域提示选项和 photonicat-host.sha256 内的 ath11k.ko。使用 tools/check-swrt-network.py 执行离线回归。恢复出厂将清除用户配置，切勿自动执行。
