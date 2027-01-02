# Sios · 光影猫一代
本地集成测试参见 [光影猫加速、终端识别及验收](Sios/docs/SWRT.md#光影猫一代本地集成测试--960a292)。下方下载链接仍指向已发布版本。


[下载 Sios-1.1.7](https://github.com/SlAlot/Sios-Photonicat1/releases/tag/v1.1.7) · [SWRT 兼容升级](https://github.com/SlAlot/ImmortalWrt_Photonicat1/releases/tag/v2.6) · [历史固件](https://github.com/SlAlot/Sios-Photonicat1/releases/tag/v2.3)

适用于 **Photonicat 1（RK3568，ariaboard,photonicat）**。光影猫二代请勿刷入。

Sios 提供蜂窝信号与载波信息、网络拓扑、网络备份与聚合、双频 Wi-Fi 和电池管理。内置模组由 QModem 拨号。外接 USB 口支持存储与外设、硬盘保活和 USB 上联。

在「系统 → USB 功能」选择「USB 上联」，接入外置 USB 网卡或开启手机 USB 网络共享，选择线路策略和上联协议后保存。默认自动识别协议。请只接入一张匹配的网卡。切回「USB 主机（存储与外设）」并保存即可停用上联。

## 下载与安装

| 设备当前状态 | 推荐方式 | 固件格式 |
| --- | --- | --- |
| 首次安装、其他系统、无法启动或更换文件系统 | [USB 线刷](#usb-flash) | 解压后的 `.img` |
| SWRT 2.3 | [在线升级](#swrt-ota) | 更新器自动选包 |
| 早期 SWRT，或无法在线下载 | [LuCI 网页升级](#luci) | 原始 `.img.gz` |
| Sios 1.1.6 | 系统 → 系统更新 → 检查更新 | 自动选择对应镜像 |
| 早期同号 1.1.7 或本地测试版 1.1.8 | [本地升级](#local) | 原始 `.img.gz` |

**刷机前**请下载配置备份，将重要文件、容器数据和数据卷另存到电脑。准备一份可恢复的旧镜像。网页升级请用固定 LAN 口连接，保持供电稳定。跨系统升级请取消“保留配置”，首次登录后重新设置，避免旧网络和拨号配置冲突。

### 选包与校验

首次安装建议使用 SquashFS。网页升级必须保持原文件系统类型。可在设备终端运行 `cat /proc/mounts`，先看是否存在挂载在 `/rom` 的 squashfs。若有，即使 `/` 显示 overlay，也选 SquashFS。无法确认时请勿猜测。

| 挂载情况 | 固件文件 |
| --- | --- |
| `/rom` 或 `/` 为 squashfs | [Sios-1.1.7-Photonicat1-squashfs-sysupgrade.img.gz](https://github.com/SlAlot/Sios-Photonicat1/releases/download/v1.1.7/Sios-1.1.7-Photonicat1-squashfs-sysupgrade.img.gz) |
| `/` 直接挂载 ext4，且没有 squashfs 的 `/rom` | [Sios-1.1.7-Photonicat1-ext4-sysupgrade.img.gz](https://github.com/SlAlot/Sios-Photonicat1/releases/download/v1.1.7/Sios-1.1.7-Photonicat1-ext4-sysupgrade.img.gz) |

下载同一发布页的 [sha256sums](https://github.com/SlAlot/Sios-Photonicat1/releases/download/v1.1.7/sha256sums)。在下载目录打开 PowerShell，执行以下命令，将结果与清单中同名文件逐字核对。校验失败请重新下载。`platform-sources.tar` 和 GitHub 自动生成的源码压缩包仅供构建使用。

~~~powershell
Get-FileHash -Algorithm SHA256 .\Sios-1.1.7-Photonicat1-*-sysupgrade.img.gz
~~~

<a id="usb-flash"></a>
### 首次安装或恢复系统 · Windows USB 线刷

**线刷会覆盖设备存储。** 确认备份完成后再操作。

1. 从[光影猫官方工具目录](https://dl.photonicat.com/tools/)下载 RKDevTool 和 DriverAssitant，安装驱动。从[一代刷机手册](https://photonicat.com/wiki/Photonicat_刷机操作手册)的主线内核章节下载 `MiniLoaderAll.bin`。
2. 把校验通过的固件解压一次得到完整 `.img` 文件。请勿将 `.gz` 直接交给 RKDevTool。
3. 按官方手册的接线及按键步骤进入 MaskROM。确认 RKDevTool 识别到一个 MaskROM 设备后再继续。跨系统如需擦除 Flash，请先核对手册对应章节，擦除会丢失原有数据。
4. 打开“下载镜像”，按手册图示在 Loader 行选 `MiniLoaderAll.bin`，在整盘镜像行选刚解压的 `.img`，整盘起始地址为 `0x00000000`。核对目标设备和文件后点击“执行”。
5. 等待工具报告成功并按手册结束连接。首次启动可能因扩容再次重启，请等待系统启动完成。

<a id="swrt-ota"></a>
### SWRT 2.3 在线升级

进入“系统 → SWRT 在线更新”，依次点击“检查更新”“下载配置备份”“下载并校验”。确认显示 **v2.6**，取消保留配置，再确认升级。该版本号供旧更新器识别，安装后系统显示 **Sios-1.1.6**。若代理源未刷新，可切换 GitHub 官方源重新检查，或使用下方网页上传方式。 进入 Sios 后再通过系统更新升级至 1.1.7。

<a id="luci"></a>
### LuCI 网页升级

1. 进入当前设备的 LuCI，打开“系统 → 备份与升级”，生成并下载备份。
2. 上传与当前文件系统匹配的 `.img.gz`，无需解压。核对校验值和机型。
3. 若提示镜像不兼容或分区布局发生变化，立即停止，禁止强制刷入。检查通过后确认升级，等待设备重启。

<a id="local"></a>
### Sios 本地升级

早期同号 1.1.7 或本地测试版 1.1.8 不会收到同版本或降级推送。请先备份，下载当前发布页中相同文件系统的镜像。手动升级时，进入“更新选项 → 本地升级”，选择对应的原始 `.img.gz`，点击“上传并校验”，核对 SHA256 后确认安装。

**升级前请备份。** 保留配置将沿用现有无线分配。如果要重新分配板载与外置网卡，请备份后不保留配置升级，这会清除原有设置。首次初始化优先使用板载 2.4 GHz 和外置 5 GHz。频宽由 AP 能力和可用信道决定，160 MHz 尚待实机验证。

### 首次登录与回退

- 默认管理地址为 [Sios](http://192.168.17.1/)，[LuCI](http://192.168.17.1:8080/) 使用 8080 端口。电脑网卡设置为自动获取地址。首次进入后立即设置管理员密码与无线密码。
- 默认无线名称为 `Sios-Photonicat1-2.4G` 和 `Sios-Photonicat1-5G`。首次刷入或恢复出厂后，两个热点均免密开放。请在可信环境中为两个频段设置密码。保留配置升级会沿用已有无线配置。插卡后检查 QModem 拨号状态，APN 默认自动获取。
- 如需回退，使用同机型的旧镜像按上面的 USB 恢复流程操作。仅在原系统上恢复与其版本匹配的配置备份。

## 从源码构建

仓库根目录保留 [SWRT 基线](SWRT-2.3.md)，历史发布工作流已停用。新版本采用已发布且校验锁定的 v2.3 底包，重新打包内核、模块、服务和管理界面。Sios/engine 包含事务引擎，Sios/qmodem 提供拨号与扫描测试源码。无需访问私有仓库。Sios 原创部分遵守 [使用条款](Sios/NOTICE-SIOS.md)，第三方代码保留各自许可证。

按 [平台依赖与验证](Sios/docs/SWRT.md) 准备 Linux 工具链、OpenWrt staging_dir（设置 STAGING_DIR）和 Rust 的 aarch64-unknown-linux-musl 目标。将 v1.1.7 附件 platform-sources.tar 解包到 ARCHIVES，在同一目录放入 [Linux 6.12.112](https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.112.tar.xz)。文件清单和 SHA256 见 Sios/tools/swrt-platform/SHA256SUMS。将 v2.3 对应的原始 img.gz 放到 Sios/out/swrt-base，保留原文件名。以下命令从仓库根目录执行，平台输出须为新路径。

~~~bash
export SWRT_FIRMWARE="$PWD"
export SWRT_PLATFORM="$HOME/pcat-host-116-final"
cd Sios
rustup target add aarch64-unknown-linux-musl
for manifest in Cargo.toml companion/backend/Cargo.toml engine/Cargo.toml; do
  cargo fetch --locked --manifest-path "$manifest"
done
bash tools/swrt-platform/build.sh "$SWRT_FIRMWARE" "$ARCHIVES" "$SWRT_PLATFORM"
SWRT_FS=squashfs bash tools/build-swrt.sh
SWRT_FS=ext4 bash tools/build-swrt.sh
~~~
