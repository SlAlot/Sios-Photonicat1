use super::*;
use std::path::PathBuf;

const MAX_TOOL_OUTPUT_BYTES: usize = 24 * 1024;
const MAX_EXEC_TIMEOUT_SECS: u64 = 60;

pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
}

pub fn specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "sios_overview",
            description: "读取 Sios 路由器整机实时总览：CPU、内存、设备与模组温度、运行时间、WAN/LAN 物理网口协商速率、5G 蜂窝信号/频段/载波聚合、在线无线与有线客户端列表、各频段 Wi-Fi 概况、今日与本月流量统计。",
            parameters: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolSpec {
            name: "sios_call",
            description: "读取或修改 Sios 原生功能模块：支持 radio_diagnostics（只读蜂窝快照）、cellular、mobile_network_status、mobile_network_save、cellular_quota_status、cellular_quota_save、wireless、wired、lan、dns、ipv6、multiwan、aggregation、repeater、firewall、client_access、client_alias_set、sqm、ddns、wireguard、upnp、guest、multicast、iptv、lan_vlan、notifications_status、notifications_clear、packages_list、system_log。",
            parameters: json!({
                "type": "object",
                "properties": {
                    "module": {
                        "type": "string",
                        "description": "要调用的 Sios 模块名称，例如 cellular、mobile_network_status、mobile_network_save、wireless、lan、firewall、client_alias_set、notifications_status、packages_list、system_log 等。"
                    },
                    "args": {
                        "type": "object",
                        "description": "传递给该模块的参数对象（只读查询可传空对象 {}）。"
                    }
                },
                "required": ["module"]
            }),
        },
        ToolSpec {
            name: "hardware_control",
            description: "读取或控制 SoftBank Air 6 硬件功能：前面板指示灯（全开/全关/分灯开关/定时熄灯）、前面板与 WPS 实体按键映射、USB 工作模式（storage/uplink/output）以及以太网口角色（auto/wan/lan）。",
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["status", "set_lights", "set_buttons", "set_usb", "set_port_mode"],
                        "description": "硬件操作类型。"
                    },
                    "dark": {
                        "type": "boolean",
                        "description": "set_lights 时使用：true 为关闭全部面板灯，false 为开启面板灯。"
                    },
                    "lamps": {
                        "type": "object",
                        "description": "set_lights 时可选：分别设置 power/status/wifi/sim/mobile/signal_1/signal_2/signal_3（布尔值或 0/1）。"
                    },
                    "schedule": {
                        "type": "object",
                        "description": "set_lights 时可选：{mode: 'disabled'|'off'|'selected', start: '22:00', end: '07:00'}。"
                    },
                    "front": { "type": "string", "description": "set_buttons：lights | wps | disabled" },
                    "wps": { "type": "string", "description": "set_buttons：lights | wps | disabled" },
                    "reset_seconds": { "type": "integer", "description": "set_buttons：5、6 或 7" },
                    "usb_mode": { "type": "string", "description": "set_usb：storage | uplink | output" },
                    "usb_policy": { "type": "string", "description": "set_usb：backup | direct | aggregate" },
                    "usb_profile": { "type": "string", "description": "set_usb：ncm | ecm | rndis" },
                    "port_mode": { "type": "string", "description": "set_port_mode：auto（自适应）| wan | lan" }
                },
                "required": ["action"]
            }),
        },
        ToolSpec {
            name: "modem_sms_and_at",
            description: "5G 模组短信与 AT 控制：读取收件箱短信（自动拼接长短信并提取验证码）、发送短信、或向 RG620T 5G 模组发送任意 AT 指令（如 AT+CESQ、AT+ECELL、AT+C5GREG?、锁频查询等）。",
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list_sms", "send_sms", "delete_sms", "exec_at"],
                        "description": "操作类型：list_sms（读取收件箱与发件箱短信）、send_sms（发送短信）、delete_sms（按 ids 删除短信）、exec_at（执行 AT 指令）。"
                    },
                    "box": {
                        "type": "string",
                        "description": "list_sms 可选筛选：inbox（收件箱）、outbox（发件箱）或 all（全部，默认）。"
                    },
                    "ids": {
                        "type": "string",
                        "description": "delete_sms 要删除的短信 ID 列表（逗号分隔，例如 1,2 或 out-1765-1）。"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "list_sms 返回最新短信条数，默认 15。"
                    },
                    "recipient": {
                        "type": "string",
                        "description": "send_sms 目标号码。"
                    },
                    "content": {
                        "type": "string",
                        "description": "send_sms 短信正文（1-160 字符）。"
                    },
                    "command": {
                        "type": "string",
                        "description": "exec_at 要执行的 AT 指令，例如 AT+CESQ。"
                    }
                },
                "required": ["action"]
            }),
        },
        ToolSpec {
            name: "uci_manage",
            description: "直接读取或修改 OpenWrt UCI 配置（如 network、wireless、firewall、dhcp、system、sios_air6_hardware、mwan3 等），支持 show、get、set、delete、add_list、del_list、commit、revert。",
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["show", "get", "set", "delete", "add_list", "del_list", "commit", "revert"],
                        "description": "UCI 操作动作。"
                    },
                    "target": {
                        "type": "string",
                        "description": "UCI 路径或配置包名，例如 wireless、network.lan.ipaddr、wireless.default_radio0.ssid=MyWiFi。"
                    },
                    "value": {
                        "type": "string",
                        "description": "set / add_list / del_list 时的目标值（也可直接写在 target 的 key=value 中）。"
                    }
                },
                "required": ["action", "target"]
            }),
        },
        ToolSpec {
            name: "system_exec",
            description: "以 root 最高权限在路由器上执行任意 Linux Shell 命令（如 ip、nft、iw、ubus、ping、traceroute、dig、ps、free、df、apk、/etc/init.d/*、自定义运维命令等）。",
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "要执行的完整 Shell 命令。"
                    },
                    "timeout_seconds": {
                        "type": "integer",
                        "description": "超时秒数（1-60，默认 20）。"
                    }
                },
                "required": ["command"]
            }),
        },
        ToolSpec {
            name: "file_manage",
            description: "在路由器文件系统上读取、写入、追加、列出目录或删除文件。",
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["read", "write", "append", "list", "delete"],
                        "description": "文件操作类型。"
                    },
                    "path": {
                        "type": "string",
                        "description": "绝对文件路径或目录路径。"
                    },
                    "content": {
                        "type": "string",
                        "description": "write 或 append 时要写入的文本内容。"
                    }
                },
                "required": ["action", "path"]
            }),
        },
        ToolSpec {
            name: "memory_manage",
            description: "管理智能体的独立持久化记忆库（/etc/sios-ai/memory.json）。该记忆库在每次对话时都会自动注入系统提示词，清空聊天或重启路由器均不会丢失。",
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "save", "delete", "clear"],
                        "description": "list 查看全部记忆；save 新增或更新记忆；delete 按 id 删除；clear 清空记忆。"
                    },
                    "id": {
                        "type": "string",
                        "description": "可选记忆 ID（更新已有记忆或删除时传入，如 mem-1 或自定义键名）。"
                    },
                    "category": {
                        "type": "string",
                        "enum": ["preference", "device", "network", "rule", "note"],
                        "description": "记忆分类：preference（用户偏好）、device（设备归属/别名）、network（网络习惯）、rule（运维规则）、note（备忘）。"
                    },
                    "content": {
                        "type": "string",
                        "description": "save 时要持久记住的事实或约定。"
                    }
                },
                "required": ["action"]
            }),
        },
        ToolSpec {
            name: "schedule_manage",
            description: "管理持久化定时提醒与全权限定时智能体任务（/etc/sios-ai/schedules.json）。支持单次（once）、每日/按星期（daily）、周期循环（interval）；支持纯消息提醒（notify）与到点唤醒智能体执行任意路由器操作并汇报（agent_task）。",
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["create", "list", "delete", "toggle"],
                        "description": "操作类型：create 创建定时任务；list 查看所有任务；delete 删除任务（id 传 'all' 可全部删除）；toggle 启用/暂停任务。"
                    },
                    "id": {
                        "type": "string",
                        "description": "delete 或 toggle 时的任务 ID（如 sched-1 或 all）。"
                    },
                    "title": {
                        "type": "string",
                        "description": "create 时的简短标题，例如 '晚间关闭面板灯' 或 '喝水提醒'。"
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["once", "daily", "interval"],
                        "description": "create 时的调度类型：once（单次）、daily（每日固定时刻）、interval（固定秒数周期）。"
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["notify", "agent_task"],
                        "description": "notify：到点直接向微信与 Sios 推送提醒文本；agent_task：到点以完整权限运行智能体执行 content 中的指令并把执行结果发到微信。"
                    },
                    "content": {
                        "type": "string",
                        "description": "mode=notify 时为提醒正文；mode=agent_task 时为到点要智能体执行的完整操作/查询指令。"
                    },
                    "delay_seconds": {
                        "type": "integer",
                        "description": "kind=once 时可选：距离现在的延时秒数（如 10 分钟后传 600）。"
                    },
                    "datetime": {
                        "type": "string",
                        "description": "kind=once 时可选：本地执行时间 'YYYY-MM-DD HH:MM'。"
                    },
                    "time_hhmm": {
                        "type": "string",
                        "description": "kind=daily 时必填：每日触发时刻 'HH:MM'，如 '08:00' 或 '23:00'。"
                    },
                    "weekdays": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "description": "kind=daily 时可选：1-7 数组（1=周一..7=周日），留空表示每天执行。"
                    },
                    "interval_seconds": {
                        "type": "integer",
                        "description": "kind=interval 时必填：循环间隔秒数（至少 60 秒）。"
                    },
                    "enabled": {
                        "type": "boolean",
                        "description": "toggle 时可选指定启用或暂停。"
                    }
                },
                "required": ["action"]
            }),
        },
        ToolSpec {
            name: "sios_notify_push",
            description: "向 Sios 网页管理面板推送一条屏幕实时弹窗提醒并记录到通知中心。",
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "通知标题" },
                    "body": { "type": "string", "description": "通知详细内容" },
                    "href": { "type": "string", "description": "可选点击跳转路由，例如 #system/agent 或 #overview" }
                },
                "required": ["title", "body"]
            }),
        },
    ]
}

pub fn execute(name: &str, args: &Value) -> String {
    let outcome = match dispatch_tool(name, args) {
        Ok(val) => json!({"ok": true, "result": val}),
        Err(err) => json!({"ok": false, "error": err.message()}),
    };
    let rendered = outcome.to_string();
    if rendered.len() <= MAX_TOOL_OUTPUT_BYTES {
        rendered
    } else {
        let clipped = truncate(&rendered, MAX_TOOL_OUTPUT_BYTES);
        format!("{clipped}...[输出已截断]")
    }
}

fn dispatch_tool(name: &str, args: &Value) -> Result<Value> {
    match name {
        "sios_overview" => Ok(crate::air6::overview()),
        "sios_call" => exec_sios_call(args),
        "hardware_control" => exec_hardware_control(args),
        "modem_sms_and_at" => exec_modem_tool(args),
        "uci_manage" => exec_uci_tool(args),
        "system_exec" => exec_shell_tool(args),
        "file_manage" => exec_file_tool(args),
        "memory_manage" => exec_memory_tool(args),
        "schedule_manage" => exec_schedule_tool(args),
        "sios_notify_push" => {
            let title = truncate(&text(args, "title"), 120);
            let body = truncate(&text(args, "body"), 500);
            if title.is_empty() || body.is_empty() {
                return Err(invalid("通知标题和正文不能为空。"));
            }
            let href = text(args, "href");
            let id = crate::air6_notify::agent_notice(
                &title,
                &body,
                (!href.is_empty()).then_some(href.as_str()),
            );
            Ok(json!({"pushed": id.is_some(), "id": id}))
        }
        _ => Err(invalid("未知的工具名称。")),
    }
}

fn exec_sios_call(args: &Value) -> Result<Value> {
    let module = text(args, "module");
    let sub = if args["args"].is_object() {
        args["args"].clone()
    } else {
        json!({})
    };
    match module.as_str() {
        "overview" => Ok(crate::air6::overview()),
        "radio_diagnostics" => Ok(crate::air6::cached_radio()["diagnostic"].take()),
        "cellular" => crate::air6::cellular(&json!({"modem": "air6"})),
        "mobile_network_status" => crate::air6_mobile::status(),
        "mobile_network_save" => crate::air6_mobile::save(&sub),
        "cellular_quota_status" => Ok(crate::air6_quota::status()),
        "cellular_quota_save" => crate::air6_quota::configure(&sub),
        "wireless" => crate::wireless::read(),
        "wired" => crate::wired::status(),
        "client_alias_set" => {
            crate::clients::set_alias(&text(&sub, "mac"), &text(&sub, "alias"))
        }
        "client_platform_set" => {
            crate::clients::set_platform(&text(&sub, "mac"), &text(&sub, "platform"))
        }
        "notifications_status" => crate::air6_notify::status(&sub),
        "notifications_clear" => crate::air6_notify::action(&json!({"action": "clear"})),
        "packages_list" => crate::air6_packages::list(&sub),
        "packages_status" => Ok(crate::air6_packages::status()),
        "system_log" => {
            let out = crate::platform::run("logread", &["-l", "80"])?;
            let lines: Vec<&str> = out.lines().collect();
            Ok(json!({"lines": lines}))
        }
        "repeater" | "usb_tether" | "usb_output" | "lan" | "guest" | "firewall" | "dns"
        | "ipv6" | "multiwan" | "aggregation" | "sqm" | "ddns" | "wireguard" | "upnp"
        | "client_access" | "multicast" | "iptv" | "lan_vlan" => {
            crate::routing::read(&module, true)
        }
        _ => Err(invalid("不支持的 Sios 模块名，可用 sios_overview、hardware_control、uci_manage 或 system_exec。")),
    }
}

fn exec_hardware_control(args: &Value) -> Result<Value> {
    let act = text(args, "action");
    match act.as_str() {
        "status" => {
            let hw = crate::platform::call("sios_air6_hardware", "status", json!({}))?;
            let port = crate::wired::air6_uplink();
            Ok(json!({"hardware": hw, "ethernet_port": port}))
        }
        "set_lights" => {
            let current = crate::platform::call("sios_air6_hardware", "status", json!({}))?;
            let dark_bool = args["dark"]
                .as_bool()
                .unwrap_or_else(|| current["dark"].as_bool().unwrap_or(false));
            let mut lamps = json!({});
            for group in [
                "power", "status", "wifi", "sim", "mobile", "signal_1", "signal_2", "signal_3",
            ] {
                let flag = args["lamps"][group]
                    .as_bool()
                    .or_else(|| args["lamps"][group].as_i64().map(|n| n != 0))
                    .unwrap_or_else(|| current["lamps"][group].as_bool().unwrap_or(true));
                lamps[group] = json!(if flag { 1 } else { 0 });
            }
            let sched_in = &args["schedule"];
            let sched = if sched_in.is_object() {
                let mut s_lamps = json!({});
                for group in [
                    "power", "status", "wifi", "sim", "mobile", "signal_1", "signal_2", "signal_3",
                ] {
                    let on = sched_in["lamps"][group]
                        .as_bool()
                        .unwrap_or_else(|| current["schedule"]["lamps"][group].as_bool().unwrap_or(false));
                    s_lamps[group] = json!(if on { 1 } else { 0 });
                }
                json!({
                    "mode": sched_in["mode"].as_str().or_else(|| current["schedule"]["mode"].as_str()).unwrap_or("disabled"),
                    "start": sched_in["start"].as_str().or_else(|| current["schedule"]["start"].as_str()).unwrap_or("22:00"),
                    "end": sched_in["end"].as_str().or_else(|| current["schedule"]["end"].as_str()).unwrap_or("07:00"),
                    "lamps": s_lamps
                })
            } else {
                let mut s_lamps = json!({});
                for group in [
                    "power", "status", "wifi", "sim", "mobile", "signal_1", "signal_2", "signal_3",
                ] {
                    let on = current["schedule"]["lamps"][group].as_bool().unwrap_or(false);
                    s_lamps[group] = json!(if on { 1 } else { 0 });
                }
                json!({
                    "mode": current["schedule"]["mode"].as_str().unwrap_or("disabled"),
                    "start": current["schedule"]["start"].as_str().unwrap_or("22:00"),
                    "end": current["schedule"]["end"].as_str().unwrap_or("07:00"),
                    "lamps": s_lamps
                })
            };
            let res = crate::platform::call(
                "sios_air6_hardware",
                "save",
                json!({
                    "section": "lights",
                    "dark": if dark_bool { 1 } else { 0 },
                    "lamps": lamps,
                    "schedule": sched
                }),
            )?;
            let _ = crate::air6_lights::notify("refresh");
            Ok(res)
        }
        "set_buttons" => {
            let current = crate::platform::call("sios_air6_hardware", "status", json!({}))?;
            let front = args["front"]
                .as_str()
                .or_else(|| current["front"].as_str())
                .unwrap_or("lights");
            let wps = args["wps"]
                .as_str()
                .or_else(|| current["wps"].as_str())
                .unwrap_or("wps");
            let reset_seconds = args["reset_seconds"]
                .as_i64()
                .or_else(|| current["reset_seconds"].as_i64())
                .unwrap_or(6);
            crate::platform::call(
                "sios_air6_hardware",
                "save",
                json!({
                    "section": "buttons",
                    "front": front,
                    "wps": wps,
                    "reset_seconds": reset_seconds
                }),
            )
        }
        "set_usb" => {
            let current = crate::platform::call("sios_air6_hardware", "status", json!({}))?;
            crate::platform::call(
                "sios_air6_hardware",
                "save",
                json!({
                    "section": "usb",
                    "usb_mode": args["usb_mode"].as_str().or_else(|| current["usb_mode"].as_str()).unwrap_or("storage"),
                    "usb_policy": args["usb_policy"].as_str().or_else(|| current["usb_policy"].as_str()).unwrap_or("backup"),
                    "usb_profile": args["usb_profile"].as_str().or_else(|| current["usb_profile"].as_str()).unwrap_or("ncm"),
                    "usb_uplink_protocol": args["usb_uplink_protocol"].as_str().or_else(|| current["usb_uplink_protocol"].as_str()).unwrap_or("auto"),
                    "usb_adb": if current["usb_adb"] == "1" || current["usb_adb"] == true { "1" } else { "0" },
                    "usb_serial": if current["usb_serial"] == "1" || current["usb_serial"] == true { "1" } else { "0" }
                }),
            )
        }
        "set_port_mode" => {
            let mode = text(args, "port_mode");
            if !matches!(mode.as_str(), "auto" | "wan" | "lan") {
                return Err(invalid("port_mode 请选择 auto、wan 或 lan。"));
            }
            let out = Command::new("/usr/sbin/sios-air6-port")
                .args(["apply", &mode])
                .stdin(Stdio::null())
                .output()
                .map_err(|_| Error::unavailable("网口模式控制"))?;
            if !out.status.success() {
                return Err(Error::new(
                    "port",
                    String::from_utf8_lossy(&out.stderr).trim().to_owned(),
                ));
            }
            Ok(json!({"applied": mode, "uplink": crate::wired::air6_uplink()}))
        }
        _ => Err(invalid("不支持的 hardware_control action。")),
    }
}

fn exec_modem_tool(args: &Value) -> Result<Value> {
    match text(args, "action").as_str() {
        "list_sms" => {
            let limit = args["limit"].as_u64().unwrap_or(15).clamp(1, 50) as usize;
            let inbox = crate::air6_cellular::raw_inbox()?;
            let raw_msgs = inbox["messages"].as_array().cloned().unwrap_or_default();
            let groups = crate::air6_cellular::message_groups(&raw_msgs);
            let mut items = Vec::new();
            for group in groups.into_iter().rev().take(limit) {
                let first = group[0];
                let phone = first["phone"].as_str().unwrap_or("");
                let direction = first["direction"].as_str().unwrap_or("incoming");
                let timestamp = group
                    .last()
                    .and_then(|m| m["timestamp"].as_str())
                    .unwrap_or("");
                let combined: String = group
                    .iter()
                    .filter_map(|m| m["content"].as_str())
                    .collect();
                let code = crate::air6_notify::extract_verification_code(&combined);
                items.push(json!({
                    "phone": phone,
                    "direction": direction,
                    "timestamp": timestamp,
                    "content": combined,
                    "verification_code": code,
                }));
            }
            Ok(json!({"count": items.len(), "messages": items}))
        }
        "send_sms" => {
            let recipient = text(args, "recipient");
            let content = text(args, "content");
            crate::air6_cellular::send(&json!({
                "section": "air6",
                "recipient": recipient,
                "content": content
            }))
        }
        "exec_at" => {
            let cmd = text(args, "command");
            if cmd.is_empty()
                || cmd.len() > 192
                || !cmd.to_ascii_uppercase().starts_with("AT")
                || cmd.bytes().any(|b| !(0x20..=0x7e).contains(&b))
            {
                return Err(invalid("请输入合法的单行 AT 指令（以 AT 开头）。"));
            }
            let reply = crate::air6_cellular::transact(&cmd)?;
            Ok(json!({"command": cmd, "response": reply}))
        }
        _ => Err(invalid("modem_sms_and_at action 请选择 list_sms、send_sms 或 exec_at。")),
    }
}

fn exec_uci_tool(args: &Value) -> Result<Value> {
    let act = text(args, "action");
    let target = text(args, "target");
    let val = text(args, "value");
    if target.is_empty() || target.len() > 256 || target.chars().any(char::is_control) {
        return Err(invalid("请提供有效的 UCI target。"));
    }
    let expr = if matches!(act.as_str(), "set" | "add_list" | "del_list")
        && !target.contains('=')
        && !val.is_empty()
    {
        format!("{target}={val}")
    } else {
        target
    };
    let uci_args: Vec<&str> = match act.as_str() {
        "show" => vec!["-q", "show", &expr],
        "get" => vec!["-q", "get", &expr],
        "set" => vec!["-q", "set", &expr],
        "delete" => vec!["-q", "delete", &expr],
        "add_list" => vec!["-q", "add_list", &expr],
        "del_list" => vec!["-q", "del_list", &expr],
        "commit" => vec!["-q", "commit", &expr],
        "revert" => vec!["-q", "revert", &expr],
        _ => return Err(invalid("不支持的 UCI 操作。")),
    };
    let output = Command::new("uci")
        .args(&uci_args)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| Error::unavailable("UCI"))?;
    let stdout = truncate(&String::from_utf8_lossy(&output.stdout), 16 * 1024);
    let stderr = truncate(&String::from_utf8_lossy(&output.stderr), 4 * 1024);
    Ok(json!({
        "exit_code": output.status.code().unwrap_or(-1),
        "output": stdout.trim(),
        "error": stderr.trim()
    }))
}

fn exec_shell_tool(args: &Value) -> Result<Value> {
    let cmd = text(args, "command");
    if cmd.is_empty() || cmd.len() > 8192 {
        return Err(invalid("命令不能为空且长度不超过 8192 字节。"));
    }
    let timeout = args["timeout_seconds"]
        .as_u64()
        .unwrap_or(20)
        .clamp(1, MAX_EXEC_TIMEOUT_SECS);
    let output = Command::new("/usr/bin/timeout")
        .args(["-k", "2", &timeout.to_string(), "/bin/sh", "-c", &cmd])
        .stdin(Stdio::null())
        .output()
        .map_err(|_| Error::unavailable("系统 Shell"))?;
    let code = output.status.code().unwrap_or(-1);
    let stdout = truncate(&String::from_utf8_lossy(&output.stdout), 18 * 1024);
    let stderr = truncate(&String::from_utf8_lossy(&output.stderr), 6 * 1024);
    Ok(json!({
        "exit_code": code,
        "timed_out": code == 124 || code == 137,
        "stdout": stdout,
        "stderr": stderr
    }))
}

fn exec_file_tool(args: &Value) -> Result<Value> {
    let act = text(args, "action");
    let raw_path = text(args, "path");
    if !raw_path.starts_with('/') || raw_path.len() > 512 || raw_path.contains('\0') {
        return Err(invalid("请提供以 / 开头的有效绝对路径。"));
    }
    let path = PathBuf::from(&raw_path);
    match act.as_str() {
        "read" => {
            let mut file = File::open(&path).map_err(|e| Error::new("io", format!("读取失败: {e}")))?;
            let mut buf = Vec::new();
            let _ = (&mut file).take(32 * 1024 + 1).read_to_end(&mut buf);
            let truncated = buf.len() > 32 * 1024;
            if truncated {
                buf.truncate(32 * 1024);
            }
            Ok(json!({
                "path": raw_path,
                "truncated": truncated,
                "content": String::from_utf8_lossy(&buf)
            }))
        }
        "write" | "append" => {
            let content = args["content"].as_str().unwrap_or_default();
            if content.len() > 256 * 1024 {
                return Err(invalid("单次写入内容不能超过 256 KB。"));
            }
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(act == "write")
                .append(act == "append")
                .open(&path)
                .map_err(|e| Error::new("io", format!("打开文件失败: {e}")))?;
            file.write_all(content.as_bytes())
                .map_err(|e| Error::new("io", format!("写入失败: {e}")))?;
            Ok(json!({"path": raw_path, "bytes_written": content.len()}))
        }
        "list" => {
            let entries = fs::read_dir(&path)
                .map_err(|e| Error::new("io", format!("无法读取目录: {e}")))?;
            let mut list = Vec::new();
            for entry in entries.flatten().take(200) {
                let meta = entry.metadata().ok();
                list.push(json!({
                    "name": entry.file_name().to_string_lossy(),
                    "is_dir": meta.as_ref().is_some_and(|m| m.is_dir()),
                    "size": meta.map_or(0, |m| m.len())
                }));
            }
            Ok(json!({"path": raw_path, "entries": list}))
        }
        "delete" => {
            fs::remove_file(&path).map_err(|e| Error::new("io", format!("删除失败: {e}")))?;
            Ok(json!({"deleted": raw_path}))
        }
        _ => Err(invalid("不支持的 file_manage 操作。")),
    }
}

fn exec_memory_tool(args: &Value) -> Result<Value> {
    let _guard = lock("state")?;
    match text(args, "action").as_str() {
        "list" => Ok(json!({"items": memory::list()?})),
        "save" => {
            let saved = memory::upsert(
                &text(args, "id"),
                &text(args, "category"),
                &text(args, "content"),
            )?;
            Ok(json!({"saved": saved}))
        }
        "delete" => {
            let removed = memory::delete(&text(args, "id"))?;
            Ok(json!({"deleted": removed}))
        }
        "clear" => {
            let count = memory::clear()?;
            Ok(json!({"cleared": count}))
        }
        _ => Err(invalid("memory_manage action 请选择 list、save、delete 或 clear。")),
    }
}

fn exec_schedule_tool(args: &Value) -> Result<Value> {
    let _guard = lock("state")?;
    match text(args, "action").as_str() {
        "list" => {
            let items = schedule::list()?;
            let enriched: Vec<Value> = items
                .iter()
                .map(|s| {
                    let mut v = json!(s);
                    v["next_run_local"] = json!(schedule::format_local_time(s.next_run_at));
                    v
                })
                .collect();
            Ok(json!({"items": enriched}))
        }
        "create" => {
            let created = schedule::create(args)?;
            let mut v = json!(created);
            v["next_run_local"] = json!(schedule::format_local_time(created.next_run_at));
            Ok(json!({"created": v}))
        }
        "delete" => {
            let count = schedule::delete(&text(args, "id"))?;
            Ok(json!({"deleted_count": count}))
        }
        "toggle" => {
            let updated = schedule::toggle(&text(args, "id"), args["enabled"].as_bool())?;
            let mut v = json!(updated);
            v["next_run_local"] = json!(schedule::format_local_time(updated.next_run_at));
            Ok(json!({"updated": v}))
        }
        _ => Err(invalid("schedule_manage action 请选择 create、list、delete 或 toggle。")),
    }
}
