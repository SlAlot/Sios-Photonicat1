#[derive(Default)]
struct NativeEvents {
    queue_fault: Option<bool>,
    members: Option<Vec<String>>,
    candidate: Option<Vec<String>>,
    uplink: UplinkWatch,
    cellular: Option<bool>,
    update: Option<String>,
}
impl NativeEvents {
    fn scan(&mut self){
        let settings=read_settings();
        if settings.allows("network") && std::path::Path::new("/usr/libexec/sios/hnat-qos").is_file() {
            let fault=crate::hnat_qos::request(None).ok()
                .and_then(|q|q["metrics"]["queue_fault"].as_u64()).filter(|&v|v<=1).map(|v|v==1);
            if let Some(bad)=fault {
                let old=self.queue_fault.replace(bad);
                if old!=Some(bad) && (bad || old.is_some()) {
                    publish(item("network","queue_health",if bad{"硬件队列回读异常"}else{"硬件队列回读已恢复"},
                        "请在智能网络中心核对限速状态。".into(),"#internet/acceleration/qos"));
                }
            }
        } else { self.queue_fault=None; }
        let live=crate::multiwan::live_status().ok();
        let members=live.as_ref().and_then(|v| {
            if crate::multiwan::live_mode(v)!=Some("aggregate"){return None}
            let rows=v["policies"]["ipv4"][v["policy"].as_str()?].as_array()?;
            let mut ids=rows.iter().map(|r|Some(r["interface"].as_str()?.to_owned())).collect::<Option<Vec<_>>>()?;
            ids.sort();
            Some(ids)
        });
        if members.is_none() || !settings.allows("network") {
            self.members=None;
        } else if members==self.candidate && self.members!=members {
            if let (Some(old),Some(new))=(&self.members,&members) {
                publish(item("network","aggregation","聚合线路分配已变化",
                    if old.len()==new.len(){"参与线路已替换，请查看线路健康状态。".into()}else{format!("策略分配从 {} 条变为 {} 条。",old.len(),new.len())},
                    "#internet/aggregation"));
            }
            self.members=members.clone();
        }
        self.candidate=members;
        let (next,preferred)=active_uplink();
        if preferred.is_some(){ self.uplink.preferred=preferred; }
        if let Some(event)=self.uplink.observe(next,settings.allows("network")){publish(event)}
        if settings.allows("quota"){check_quotas()}
        if let Some(up)=crate::device_runtime::modem().and_then(|v|v["up"].as_bool()){
            if self.cellular.replace(up)==Some(!up)&&settings.allows("network"){
                publish(item("network","cellular",if up{"蜂窝网络已连接"}else{"蜂窝网络已断开"},"拨号接口状态已变化".into(),"#internet/cellular"));
            }
        }else{self.cellular=None}
        if settings.allows("update") &&
            crate::device_runtime::json_file("/tmp/swrt-upgrade/state.json").is_some_and(|v|v["phase"]=="available") &&
            let Some(v)=crate::device_runtime::json_file("/tmp/swrt-upgrade/release.json") &&
            let Some(ver)=v["version"].as_str().filter(|s|s.len()<=24&&crate::air6_update::version(s).is_some()) &&
            self.update.as_deref()!=Some(ver){
                self.update=Some(ver.into());
                publish(item("update","available","发现系统更新",format!("Sios {ver}"),"#system/update"));
            }
        for (key,category,title,route) in [
            ("sms","sms","收到短信提示","#internet/cellular/sms"),
            ("wps-start","button","WPS 配对已开启","#system/buttons"),
            ("wps-stop","button","WPS 配对窗口已结束","#system/buttons")]{
            let p=format!("/var/run/sios-observe/{key}");
            if fs::remove_file(p).is_ok() && settings.allows(category){
                let kind=if key=="sms"{"sms_incoming"}else{key};
                publish(item(category,kind,title,String::new(),route));
            }
        }
    }
}
