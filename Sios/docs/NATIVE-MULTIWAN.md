# 网络备份与网络聚合强制规范

所有提供这两项能力的机型必须共用 [Sios 原生后端](../adapters/native-multiwan/)。只适配线路归属、硬件能力、热插拔和平台依赖。禁止移植其他机型前端、构建时替换页面、引入第二套线路选择器，或在异常时回退到 MWAN3。依赖缺失时关闭对应能力、深链接与写入口，报告未接入。

## 接线与权限

1. 用 catalog 精确查询 `multiwan`、`aggregation`、`config_submit/multiwan`、`config_submit/aggregation`、`config_status`。保留当前 Sios 勾选、优先级和草稿交互。分别检查读取与提交权限，聚合联改顺序须同时有备份写权限。顺序和成员共用一个 revision、一个任务、一次回退。丢响应按原任务查询，禁止重新提交。
2. 将 multiwan.rs 和 multiwan/ 接入事务引擎，调用 service 和 stop，注册 native-multiwan 和 native-multiwan-stop。安装同目录 procd 服务、启动与停止链接。按设备核对 ownership、vendor_guard 与热插拔使用同一把锁，禁止照搬样例的接口名。根据 netifd、QModem 实例、别名与总线确认实际三层设备。内置模组不能再作为 USB 上联。热插拔保留用户顺序，不重启拨号，不重写 APN。
3. `/etc/config/mwan3` 仅保留 UCI 策略数据。移除 mwan3、跟踪进程、启动项、LuCI 包、旧事件脚本和 ubus 依赖。检查保留配置升级后的 overlay 残留。禁止同时启动两套服务。核实 ip-full、iputils-ping 的 -m 和 -I、nftables 的 fib、numgen、ct mark、vmap 和 destroy table。检查代理、VPN、硬件加速与 mark 掩码 0x00ff0000、路由表 117–120、规则优先级 11697–11704 无冲突。
4. 单线不对业务流量分流，多线服务不得直接触发重拨。单次丢包、单纯 ICMP 不通、备份切换、聚合成员变化均不得作为拨号故障。光影猫由 QModem 单独复核持续失联，见 [蜂窝出口恢复](SWRT.md#蜂窝出口恢复)。多线按独立出口探测，连续失败三轮才判离线，恢复两轮再回切。备份按优先级选路，聚合对同级健康线路的新 IPv4 连接分配，未选线路按序兜底。主路由归 netifd。禁止清全局连接跟踪、改 IPv6 默认路由或宣称单连接叠速。
5. 用 `config_status` 和原读取方法核对策略、成员、顺序及健康状态。过期状态或缺少规则不能报告成功。失败恢复原策略并回读。停用时只清理本服务持有的表和规则。

## 必过验收

- 在完整解包目录运行 `python3 tools/check-native-multiwan.py ROOTFS`，缺依赖、旧服务残留都阻止交付。用 `python3 tools/check-aggregation-ui.py` 验证桌面和手机。验证拒绝越权、缺失设备、重复接口、陈旧版本、失败回退。
- 在隔离网络命名空间加载引擎实际生成的规则，核对本地网段、代理标记和主路由。真机需授权。记录单蜂窝弱网、双线上线、优先级保存重开、断线与恢复、并发新连接分布、重启持久化和 QModem 会话连续性。分别提交离线与真机证据，缺一项就明确标为未验证。
