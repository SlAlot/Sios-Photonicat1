# Sios 设备接入与验收

接入和交付必须执行 [AI 通用设备验收](AI-ACCEPTANCE.md)，按目标分别记录资源、运行证据和未测项。

**强制要求**　网络备份和网络聚合必须共用 [Sios 原生策略引擎](NATIVE-MULTIWAN.md)，保留当前 Sios 前端。禁止安装或调用 MWAN3 服务，只允许兼容其 UCI 数据。完整镜像必须通过 `python3 tools/check-native-multiwan.py ROOTFS` 才能交付这两项能力。

没有现成机型实现时先走 [从原厂源码接入](FIRST-PORT.md)。隔离已有机型代码，单独记录已接通的链路和未验证项。

按 [AI 接入流程](AI-PORT.md) 生成单项记录并选择适用的反例。用 `python3 tools/port-plan.py aggregation multiwan` 查看一个同时涉及两项权限的例子。

## 从一个功能开始

用 Git 核对 main 的提交和当前工作区，保留已有修改。记录设备、底包、目标架构、管理口和恢复入口。先按 AGENTS.md 查精确接口，读取对应组件，做一次缺设备和只读会话的验证。写入须另查方法与配置任务。默认使用本地 Provider，参考 [协议](PROVIDER.md)。同名 RPC 共享现有契约，只有新增方法才扩充契约。

安装目标 Rust 工具链后，在仓库根目录运行。输出目录必须不存在。此命令仅测试和暂存 Sios，不打包整机，也不向设备发命令。

```sh
# 通用 Provider 示例，按实际平台替换目标
python3 tools/verify-port.py aarch64-unknown-linux-musl out/dev-01
# 光影猫开发环境
python3 tools/verify-port.py --swrt aarch64-unknown-linux-musl out/pcat-01
```

原生自定义适配器加 --custom。光影猫可加 --ui 运行 Playwright，需安装 Chromium、中文字体和相应依赖。无浏览器的 WSL 可把暂存的 www-sios 复制到浏览器所在机器，运行 `python3 tools/check-port-ui.py 路径/www-sios`。入口按顺序测试电池、SWRT 页面、USB 上联提交与重载、独立双频与合一、网络聚合、旧模块缓存升级。可设置 SIOS_BROWSER=msedge。使用暂存对应提交的测试脚本，避免 Python -O。该套件使用模拟设备，不写路由器。不要向测试页面输入真实凭据。通用检查只覆盖暂存注册和本地夹具，不能代表目标设备可用。整机还需核对驱动、动态库、服务链接与防火墙规则。

## UI 和网络拓扑

发布时由 tools/stage.py 根据 JS、CSS 内容生成带版本的模块目录，HTML 与样式引用一并更新。禁止只改 app.js 的查询参数、只更新根目录脚本或把新旧模块混装。部署前检查暂存目录和完整页面引用，回退时一起恢复入口、样式和对应模块目录。

主入口为 web/app.js，拓扑只有 web/topology.js 与 web/topology.css 一套。按会话 capabilities.features 中的 topology 开启，按实际 methods、ports 和 clients 显示节点与跳转。只上报实际存在的频段。网口 name 用于关联，label 用于显示。上联名、设备号和物理口映射来自目标。不要在打包时注入另一份 JS，或先渲染一套列表再用异步结果替换整页。

| 用途 | 源码路径 | 约束 |
| --- | --- | --- |
| 通用机身 | web/icons/topology-device.svg | 替换为自包含 SVG，保留 viewBox，避免外部引用 |
| 光影猫一代 | web/photonicat-1.png | 透明 PNG。当前 1498 × 960 的轮廓裁切只适用于这张图，换图后调整 topology.css 中 data-render 选择器 |
| 管理入口、供电、计划、校准 | web/icons/pcat-power.svg、pcat-charge.svg、pcat-schedule.svg、pcat-calibrate.svg | 24 × 24 蒙版，颜色与尺寸由主题和组件提供 |

暂存后的路径为 www-sios 下的同名相对路径。新增设备使用本地静态资源，禁止把接口返回的任意 URL 或 HTML 传给图标。用 web/ui.js 的 settingsPage、card、statusList、field、settingRow 和标准按钮组。表单不能在自动刷新中丢失草稿。验收包括 390 和 1440 像素、明暗主题、窄屏换行、图标中心、固定导航遮挡、直接访问链接、切换页面和刷新。

## 电池可选接口

构建时也可用 [设备声明](DEVICE-POLICY.md) 的 `battery` 选择关闭、只读或跟随适配器。

普通设备默认关闭。Provider 在 adapters/provider.json 现有列表内合并以下声明，保留其他功能。只读需 hardware_status 与 battery。要同步右上角图标，在 overview 返回同一份 power，且 grants 必须包含 hardware_status。未授权、过期或设备不在时省略 power 或返回 null。不能用零代替读数。电池状态独立于是否有模组。

```json
{"methods":["overview","hardware_status"],"features":["battery"]}
```

hardware_status 无参数。以下为模拟返回的 data。percent 是 0 至 100 的数值，external 是外部电源存在标志，不代表正在充电。只读设备可只返回这两项。电压为 mV，容量为 mAh，boardC 为摄氏度。未知字段省略。stale 为 true 或 available 为 false 时隐藏顶栏读数、禁用写入。

```json
{"ok":true,"power":{"percent":86,"external":true,"batteryMv":4070,"supplyMv":4980,"boardC":43,"raw":83,"reference":97,"capacity":6800,"mode":"manual","revision":"example-revision"}}
```

通用页面为 #system/battery。光影猫保留 #system/photonicat。写入仅在完整实现以下策略时增加 battery_policy 与 hardware_save。请求外层 section 为 power，payload 是序列化一次的 JSON 字符串。内层包括 section、confirm=true、当前 revision、capacity、reference 和 action。设备校验会话、修订号、原值和白名单，拒绝多余字段，不能相信浏览器校验。

| action | 附加输入和回读 |
| --- | --- |
| Manual | 关闭自动开关机，mode 为 manual |
| Ups | minutes 为 1 至 600 的整数，接入外部电源，回读 ups 和延时 |
| Daily | start、stop 为不同的本地 HH:MM，回读 daily 和两个时间 |
| Capacity | mah 为 1000 至 20000 的整数，校验容量并重置基准 |
| Full | 接通电源、满足驱动采样条件，回读校准基准 |
| Reset | 回读原厂基准 |

成功必须返回 ok 和新的 power，并用 hardware_status 再读。保存前记录旧策略，失败时由设备服务回退。超时先读状态，不盲重试。通用 Provider 自行实现驱动事务，参考 adapters/swrt/power.rs。仅关闭写入时去掉 battery_policy，其他硬件仍可用 hardware_save。完全关闭时移除两项能力并停止输出 power。在 SWRT 暂存覆盖层放置 etc/sios/disable-battery 即可禁止 Sios 对电池的读写，移除后重新发现能力。此开关不会停止底层 MCU 或供电服务。

## QModem 和无线

QModem 负责识别、拨号和重拨。Sios 通过已绑定的实例读状态，用 companion/backend/src 下的 catalog、sampling、radio、temperature、session_qos 处理采集。禁止创建第二个拨号守护进程，禁止碰内置模组所在 USB 控制器。自动 APN 不写死运营商。换卡、曾保存 APN、用户主动停拨、启动、掉线恢复都要单测。区分副载波已配置与已激活，邻区、QCI、RSSI、温度缺失时不构造数据。

出厂配置由 adapters/swrt/radios.py 生成。仅在两个名字严格配对为 Sios-机型-2.4G 和 Sios-机型-5G 时，伴随后端的 wifi_unify 才取共同前缀。其他组合沿用 2.4 GHz 名称。合一前展示目标，通过 panel_control 的 host_prepare 获取预览，确认后用 host_execute 提交一次，使用 panel_read 的 wifi_pairing_status 核对双频运行。拆分仅在备份与当前配置匹配时原样恢复。升级保留现有配置时不要强改用户 SSID。

## 交付

按功能列出读取、写入、权限、回读、测试证据、未验证项和回退。模拟、旧镜像离线测试、真机只读与真机写入分别报告。禁止把入口可见、打包成功或模拟成功写成实机通过。管理页面只在 LAN 开放，保留 LuCI 8080 和恢复路径，不擅自刷写或发布。

<a id="uplink-ui"></a>

## USB、网口与流量验收

1. 先检查目标会话的 hardware_status、hardware_save、usb_tether 和对应的配置权限。系统已有 USB 功能时，网络页不重复显示 USB 分组。USB 上联设置从工作模式进入。仅有独立网络接口的 Provider 应保留可达入口。沿用 web/hardware.js 的 usbControls、usbModeCard、diskKeepaliveCard，只转换数据和保存参数。切换模式同步隐藏无关表单，未接盘、已挂载、已连接电脑和只读账号都要检查。禁止默认开放 ADB 或串口。外口安全限制和断线确认必须保留。
2. 以有线物理状态判断“未接网线”，未知值不得当成断线。已设为 LAN 时优先显示该角色。插线后再区分地址、默认路由和外网健康。使用“固定 WAN”“固定 LAN”“WAN/LAN 自适应”，只对可切换口提供选项。用手机和桌面检查概览、网络、物理网口和深链接。
3. overview.system.traffic 的 today 和 month 各需要 Bytes、DownBytes、UpBytes 三个后缀，单位为字节。零值显示 0 B，缺失或过期显示未知。六项必须来自同一计量范围和周期，历史总量无法拆分时标记 todayPartial 或 monthPartial。核验周期切换、计数回绕、重启持久化和上联变更。交付时说明计量接口范围。
4. 真机只读检查区分拨号配置、实际出口、载波配置与激活。无邻区或 QoS 数据时保留查询状态。单线上网无法证明双线切换或分流。分开记录实机、模拟与未测项，获得授权后才做断线、换卡和模式切换。

### 聚合线路与主备顺序

- 读取 `aggregation` 时按主备优先级返回 `lines`，用稳定的 `key` 标识线路。支持在同一事务中修改主备顺序的适配器才返回 `order_supported: true`。前端还需同时获得 `aggregation` 和 `multiwan` 写权限。旧适配器保留原有勾选功能。
- 通过 `config_submit` 提交 `aggregation`，`lines` 只含参与聚合的线路键。仅在调整顺序时附带 `order`，其中当前线路必须各出现一次。设备须校验权限、修订号、完整顺序和启用时至少两条所选线路在线。禁止拆成两次独立写入。
- 已选线路同级分流。全部离线时按顺序使用未选线路。关闭聚合后按完整顺序备份。通过 `config_status` 确认结果，再读取 `aggregation` 和 `multiwan` 核对顺序、参与线路和策略。失败时一起回退顺序和聚合配置。
- 用 `python3 tools/check-aggregation-ui.py` 检查深浅模式、移动端、键盘、勾选框焦点对比度、移动后保存回读和旧接口兼容性。用 `tools/check-swrt-links.sh` 在一次性事务引擎副本上检查策略。真机切换另行授权。

## 原生底层强制验收

所有设备必须执行[五项底层核查](NATIVE-PLATFORM.md)，覆盖设备暂停、代理与卸载、Sios-AI、通知及加速调度。必须检查真实数据来源、权限、回读和恢复。缺失或未实测的能力不得宣称已适配完成。

## 交付前复核

必须完成 [AI 接入与交付门槛](PORT-EVIDENCE.md) 的能力分类、机器清单和异常场景。按权限区分离线证据和已授权真机证据。

## 短信编辑器

使用 Playwright 运行 python tools/test-sms-editor.py，只使用本地模拟数据。桌面端从 768 px 起使用模态框，窄屏使用原详情页。调整窗口宽度时保留草稿。确认发送前不得调用发送接口，取消或失败后保留正文，成功后检查发件箱。适配器仍须按实际能力开放收发与转发。模拟回归不能替代经授权的实卡收发及转发到达验证。
