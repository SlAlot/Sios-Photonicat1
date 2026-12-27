# Sios-Photonicat1

光影猫一代（RK3568，ariaboard,photonicat） · [正式版](https://github.com/SlAlot/Sios-Photonicat1/releases/latest) · [SWRT 2.3 归档](https://github.com/SlAlot/Sios-Photonicat1/releases/tag/v2.3)

## 升级

先备份用户数据并准备同机型的恢复镜像。检查 /proc/mounts，/rom 为 squashfs 则选择 squashfs，根目录直接挂载 ext4 则选择 ext4。不要跨文件系统升级。使用固定 LAN 口并保持供电。跨系统请取消保留配置，刷入后重新设置密码和网络。

SWRT 2.3 可从原在线更新入口升级，兼容版本 v2.4 安装后为 Sios-1.1.6。更早版本没有在线入口时请通过 LuCI 手动上传同类型 sysupgrade 包，校验 sha256sums，平台校验失败时停止。管理入口为局域网网关，LuCI 使用 8080。回退请用同类型的旧版恢复镜像，勿导入跨版本配置。

## 从源码构建

仓库根目录保留 [SWRT 基线](SWRT-2.3.md)，历史发布工作流已停用。新版本采用已发布且校验锁定的 v2.3 底包，重新打包内核、模块、服务和管理界面。Sios/engine 包含事务引擎，Sios/qmodem 提供拨号与扫描测试源码。无需访问私有仓库。Sios 原创部分遵守 [使用条款](Sios/NOTICE-SIOS.md)，第三方代码保留各自许可证。

按 [平台依赖与验证](Sios/docs/SWRT.md) 准备 Linux 工具链、OpenWrt staging_dir（设置 STAGING_DIR）和 Rust 的 aarch64-unknown-linux-musl 目标。将 v1.1.6 附件 platform-sources.tar 解包到 ARCHIVES，在同一目录放入 [Linux 6.12.112](https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.112.tar.xz)。文件清单和 SHA256 见 Sios/tools/swrt-platform/SHA256SUMS。将 v2.3 对应的原始 img.gz 放到 Sios/out/swrt-base，保留原文件名。以下命令从仓库根目录执行，平台输出须为新路径。

~~~bash
export SWRT_FIRMWARE="$PWD"
export SWRT_PLATFORM="$HOME/pcat-host-116"
cd Sios
rustup target add aarch64-unknown-linux-musl
for manifest in Cargo.toml companion/backend/Cargo.toml engine/Cargo.toml; do
  cargo fetch --locked --manifest-path "$manifest"
done
bash tools/swrt-platform/build.sh "$SWRT_FIRMWARE" "$ARCHIVES" "$SWRT_PLATFORM"
SWRT_FS=squashfs bash tools/build-swrt.sh
SWRT_FS=ext4 bash tools/build-swrt.sh
~~~

正式版外口固定为 USB 主机，支持存储、硬盘保活和外接 USB 上联。内置蜂窝模组由 QModem 管理。
