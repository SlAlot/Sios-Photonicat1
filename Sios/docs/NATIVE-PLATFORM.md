# 原生底层接入与验收

接入者必须逐项核查本页和[原生多线路](NATIVE-MULTIWAN.md)。对每一项记录设备证据、读方法、写方法或 kind、ACL、运行回读、失败回退和未测项。驱动或事件源缺失时，关闭对应能力并说明原因。不能仅移植网页、仅检查文件存在或用其他机型的测试结果放行。

## 五项必查

1. **设备暂停**。用 client_access 和 config_submit/client_access，经 config_status 回读。只认 Sios 所有、单个 MAC、LAN 到 WAN 的受管规则。forward 早期拦截须先于 flowtable 与 established，保留 forward_lan 和管理访问。用现有连接、新建连接和另一台设备分别验证暂停、解除及重启，不得清空全局连接表。
2. **代理与直连并存**。用 flow_acceleration 和 config_submit/flow_acceleration 核对配置及当前 nft 链。仅允许经核实的多线路位 0x00ff0000，其他包标记、连接标记、tun 和 utun 双向绕开卸载。目标插件有不同隧道名或标记时必须增加对应规则。实测代理启停、直连、DNS、网络备份和聚合，禁止用全局关闭加速代替分流。不得安装 MWAN3。
3. **Sios-AI**。agent_status 和 agent_action 使用本机授权。身份来自本机版本、端口、当前 QModem 实例与独占所有者。只公布已安装且获准的工具，工具执行端也要检查。不得沿用样机身份、固定串口或额外轮询 AT。缺少授权会话时，短信及蜂窝写入回到受控页面。验证换模组、多实例、旧缓存和未知值。
4. **通知**。notifications_status 和 notifications_action 分权，概览未读数也检查读权限。核对插拔、主线路变化、蜂窝状态、额度、温度、存储、异常重启、更新结果、短信提示与支持的实体按键。按来源隐藏不适用类别。验证首次基线、重复、关闭、过期、已读、进程重启及深链接。运行目录 /var/run/sios-observe 只允许 root 访问，只存必要指标和事件标记，禁止写入短信、凭据或原始回包。
5. **硬件加速与调度**。区分已设置、运行就绪和流量真实命中。支持硬件队列时统一复用智能网络中心与智能网络调度。hnat_qos 只读，hnat_qos_save 还须具备读权限，校验旧模式和旧策略，写后回读、失败恢复、重启恢复。只读用户不得操作开关，无驱动时菜单、深链接及直接 RPC 全部关闭。披露适用出口、分类依据和计数单位。缺少驱动数据时不得模拟游戏识别、带宽、时延或优先级收益。RFS 仅在支持的内核与代理进程运行期间接管空表，退出时仅恢复自身未被修改的值。禁止复制其他平台的 IRQ、CPU 掩码或队列号。

## 接入与放行

- 原生 OpenWrt 将 adapters/native-platform/010-sios-forward.patch 应用到对应 firewall4 源码。安装 steering 到 /usr/libexec/sios/steering、sios-steering 到 /etc/init.d/，模式 0755，创建 S97 和 K03 链接。SWRT 离线覆盖层由 stage.py 完成，同一目标只应用一次。上下文不匹配必须停下审查。
- 旧事务引擎只在一次性目录由 adapters/swrt/build-engine.py 调用 install.py。通用实现默认不提供特定机型的灯光与按键写入。目标有独立硬件实现时必须绑定实际处理器、旧值检查与回读。不得覆盖开发者源目录。
- 运行 python3 tools/test-native-platform.py 和 python3 tools/verify-port.py TARGET NEW_OUT --swrt。对完整根文件系统另运行 python3 tools/check-native-platform.py ROOTFS，具备硬件队列时追加 --queues。检查原生多线路、ACL、服务、通知发送端和接收端。不得把离线覆盖层当作完整根文件系统。
- 桌面和手机各验证一次无权限、只读、可写。真机测试须先获授权并记录原值，回退时还原受管策略、停止新增服务、恢复匹配版本的 firewall4 和引擎，再核对 LAN 管理、蜂窝拨号及默认路由。没有硬件实测证据时标记待验证。

## 可复用的平台边界

- [MediaTek 反馈 ABI v1](../adapters/mediatek/common/feedback.rs) 只处理 25 个无符号字段的观测样本。入口和出口 ifindex 必须非零且不同。仅自动模式、当前蜂窝出口、有效场景和布尔标记可以续期。驱动必须独立处理采样过期和寄存器回退。不同 ABI 禁止直接复用。调用方收到 None 时清理窗口，不推断队列编号。
- [AI 只读策略](../adapters/native-platform/agent_policy.rs) 在声明和实际执行两处约束工具。扩展前核实会话、字段白名单与数据来源。禁止把整份日志作为诊断返回。写操作走管理页面。
- 多线路 reason 区分未连接、路由未就绪、探测波动、恢复确认、单线路、已选和备用。聚合成员连续两次一致后发布变化通知。allocation 为新连接策略权重，实际流量另行取证。
- 代理队列只接管空表。记录 ifindex 和写入值，管理员指定 steering_flows 或关闭 packet_steering 时停止接管。热插拔和恢复测试见 tools/test-native-platform.py。
- 使用 [交付清单](PORT-EVIDENCE.md) 记录缺口。tools/test-port-evidence.py 覆盖不同配置清单的漂移、越权声明、虚报实测和反馈窗口校验。
