import {el,button,card,hint,select,field,formSection,passwordField,settingRow,settingsPage,statusList} from './ui.js';
import {writable,feature} from './features.js';
import {integratedProfile} from './display.js';
import {patchReadings} from './readings.js';
import {hasDraftConflict,hasFormDraft,rebaseDraft} from './drafts.js';

export function wiredPages({getSnapshot,setSnapshot,portModes,roleName,linkState,outlet,apply,call,configure,editableDraft,acceptDraft,render,confirm,luci}){
function portSettings(port,wired) {
  let revision=getSnapshot()?.config_revision,baseMode=port.port_mode,conflict=false,guard=wired;
  const status = outlet();
  const control = select('mode',portModes,port?.port_mode || 'wan');
  const adaptive = control.querySelector('option[value="auto"]');
  function paintAdaptive(value) {
    adaptive.disabled = (feature('swrt') || value.direct_gmac === true) && value.adaptive_available !== true;
  }
  paintAdaptive(port);
  const live = el('strong',{id:'port-live-role'},roleName(port));
  const carrier = el('span',{id:'port-live-link'},linkState(port.carrier));
  const detection = el('span',{id:'port-detection'});
  const detectionRow = el('div',{});
  function paintStatus(value) {
    live.textContent=roleName(value);
    carrier.textContent=linkState(value.carrier);
    const labels = {
      unplugged:'等待插入网线', detecting:'正在探测上游', lan:'探测完成，已接入局域网',
      dhcp:'检测到上游 DHCP', pppoe:'检测到 PPPoE 接入',
      protocol_mismatch:'已识别为 WAN，请核对有线上网方式',
      loop:'检测到与本机 LAN 地址相同的 DHCP 服务器，请核对接线或 LAN 地址', error:'暂时无法探测，正在重试',
    };
    detection.textContent=labels[value.detection] || '等待设备报告';
    detectionRow.hidden=value.port_mode!=='auto';
  }
  detectionRow.append(statusList([['自适应检测',detection]]));
  paintStatus(port);
  const review=button('核对最新配置',()=>apply(review,status,async()=>{
    const [data,details]=await Promise.all([call('overview'),call('wired')]);return updatePort(data.uplink||{},data.config_revision,true,details);
  }));
  const restriction=el('div',{});
  function allowed(){return guard?.fixed_wan_required===false && writable('port') && (!feature('swrt')||guard?.editable===true);}
  function paintGuard(){
    const locked=!allowed();
    control.disabled=locked;
    restriction.hidden=!locked;
    const key=[guard?.fixed_wan_required,guard?.vlan?.supported&&guard?.vlan?.id!=null,guard?.iptv_reserved].join(':');
    if(restriction.dataset.guard===key)return;restriction.dataset.guard=key;
    if(locked && guard?.iptv_reserved){restriction.replaceChildren(hint('电视专口使用固定 WAN。关闭电视专口后可以切换网口角色。'),iptvLink());return;}
    if(locked){const managed=guard?.vlan?.supported && guard.vlan.id!=null;
      restriction.replaceChildren(hint(managed?'运营商 VLAN 使用固定 WAN。先移除标签，才能改为 LAN 或自动识别。':guard?.fixed_wan_required===true?'当前 WAN 使用自定义设备，无法直接切换角色。':'未确认有线接口配置，暂不能切换角色。'),
        settingRow(managed?'管理运营商 VLAN':'查看有线网络',managed?'#internet/wired/setup':'#internet/wired','ethernet-port'));}
  }
  paintGuard();
  const form = el('form',{class:'settings-form'},field('工作方式',control),restriction,
    hint(feature('swrt')?'仅改变机身 WAN 口。LAN 口始终用于局域网。自适应在插线后检测 DHCP 上游，宽带拨号和静态地址请选择固定 WAN。':port.direct_gmac
      ? '请从固定 LAN 口或 Wi-Fi 管理设备。自适应会在插线后探测 DHCP 和 PPPoE，未识别到上游时接入 LAN。静态地址和运营商 VLAN 请使用固定 WAN。'
      : '请通过其他 LAN 口或 Wi-Fi 管理设备。自动模式根据上游 DHCP 响应判断角色。'),
    el('div',{class:'form-buttons'},button('应用',()=>{}, {primary:true,submit:true}),review),status);
  const submit = form.querySelector('button[type="submit"]');
  editableDraft(form,status,'port-mode',revision||port.port_mode,()=>render(true));
  form.dataset.operation = 'network';
  conflict=hasDraftConflict(form);
  form.refreshAvailability=()=>{submit.disabled=conflict||!baseMode||!allowed();review.hidden=!conflict;control.disabled=!allowed();};form.refreshAvailability();
  async function updatePort(value,nextRevision,manual=false,details){
    guard=details;paintGuard();form.refreshAvailability();
    paintAdaptive(value);paintStatus(value);
    if(value.port_mode===baseMode&&revision===nextRevision&&!conflict)return true;
    if(hasFormDraft(form)){
      conflict=true;form.refreshAvailability();status.textContent='设备网口配置已变化，草稿已保留。请核对后继续。';
      if(!manual||!await confirm('核对网口配置','设备当前工作方式：'+(portModes[value.port_mode]||'未知')+'。保留草稿并使用最新配置版本。','保留修改并继续'))return false;
    }
    revision=nextRevision;baseMode=value.port_mode;
    rebaseDraft(form,{mode:baseMode},revision||baseMode);conflict=false;form.refreshAvailability();return true;
  }
  form.addEventListener('submit', event => {
    event.preventDefault();
    if(conflict||!baseMode||!allowed())return;
    apply(submit,status,async () => {
      const target = control.value;
      control.disabled = true;
      try {
        if(await configure('port',{mode:target},revision,status)) {
          setSnapshot(await call('overview'));
          revision=getSnapshot().config_revision;
          baseMode=getSnapshot().uplink?.port_mode;
          paintAdaptive(getSnapshot().uplink||{});paintStatus(getSnapshot().uplink||{});
          acceptDraft(form,revision||target);
        }
      } finally { form.refreshAvailability(); }
    });
  });
  const screen=card('网口工作方式',
    statusList([['网口',port.port_label || 'WAN / LAN'],['当前角色',live],
      ['链路',carrier]]),detectionRow,form);
  screen.updatePort=updatePort;return screen;
}

function iptvLink() {
  return settingRow('IPTV 专口','#internet/iptv','iptv-screen','','查看电视 VLAN 与机顶盒端口');
}
function wiredSettings(details,data,edit) {
  const current = details.data;
  const portRow=port=>port?.port_mode ? settingRow('WAN/LAN 网口设置','#internet/ports','ethernet-port',roleName(port),'角色切换与链路状态') : null;
  const portLink = portRow(current?.uplink||data.uplink);
  if (!current) return settingsPage(card('有线上网',hint(details.error || '上网配置暂不可用。'),
    button('重试',()=>void render(true))),portLink?card('物理连接',portLink):null);
  const protocols = {dhcp:'自动获取 IP（DHCP）',pppoe:'宽带拨号（PPPoE）',static:'手动地址（静态 IP）'};
  let latest = current, conflict = false;
  const readings = el('div',{id:'wired-readings'});
  function runtime(value) {
    const state = value.runtime || {}, uplink = value.uplink || {};
    const errors = Array.isArray(state.errors) ? state.errors.map(item=>item.code || '').filter(Boolean) : [];
    const addresses = (state.addresses || []).map(item=>item.address).filter(Boolean).join('、');
    const errorLabels={NO_DEVICE:'上网接口尚未准备好，请检查接线及网口模式',AUTH_TOPEER_FAILED:'宽带账号或密码未通过验证',
      PEER_AUTH_FAILED:'上游认证失败',CONNECT_FAILED:'连接上游失败',IP_CONFIG_FAILED:'地址分配失败'};
    const description = !state.known ? '状态暂不可用' : uplink.role === 'lan' ? '当前网口用作 LAN'
      : uplink.carrier===false ? '未连接网线' : state.up===true ? '有线接口已连接' : state.pending===true ? '正在建立连接' : uplink.carrier!==true?'链路状态未确认':'尚未建立连接';
    return el('div',{},statusList([['连接状态',description],['上网方式',protocols[value.protocol] || value.protocol || '未知'],
      ['IP 地址',addresses || (state.known?'尚未分配':'未确认')],['当前网口',roleName(uplink)],...(value.vlan?[['互联网 VLAN',value.vlan.supported?(value.vlan.id==null?'未标记':'VLAN '+value.vlan.id):'未确认']]:[])]),
      errors.length && uplink.carrier !== false ? hint('连接未建立：'+errors.map(code=>errorLabels[code]||code).join('、')+'。') : null);
  }
  readings.append(runtime(latest));
  if(!edit){
    const assigned=el('div',{});
    function updateAssigned({runtime:r}){
      const values=a=>[...new Set(Array.isArray(a)?a.filter(v=>typeof v==='string'&&v.trim()):[])];
      const text=a=>r?.known?values(a).join('、')||'未报告':'未确认';
      const gateways=Array.isArray(r?.routes)?r.routes.filter(v=>v?.target==='0.0.0.0'&&Number(v.mask)===0&&v.mask!=null&&v.nexthop!=='0.0.0.0').map(v=>v.nexthop):[];
      patchReadings(assigned,el('div',{},statusList([['IPv4 默认网关',text(gateways)],['接口 DNS',text(r?.dns)],['运行设备',text([r?.device])]])));
    }
    updateAssigned(current);
    const assignment=el('details',{class:'advanced-fields'},el('summary',{},'接口详情'),assigned);
    const setup=current.iptv_reserved?iptvLink():current.editable?settingRow('上网配置','#internet/wired/setup','sliders-horizontal','','连接方式与运营商 VLAN'):integratedProfile()?settingRow('查看上网配置','#internet/wired/setup','sliders-horizontal','只读','当前为自定义 WAN 配置'):settingRow('打开接口设置',luci+'admin/network/network','globe','LuCI','自定义 WAN 配置');
    const links=card('连接与端口',setup,portLink),content=settingsPage(card('当前连接',readings,assignment),links);
    content.classList.add('settings-directory','wired-directory');
    content.updateWired=value=>{if(!!value.editable!==!!latest.editable||!!value.iptv_reserved!==!!latest.iptv_reserved){void render(true);return false;}latest=value;readings.replaceChildren(runtime(value));updateAssigned(value);const row=portRow(value.uplink);patchReadings(links,card('连接与端口',setup.cloneNode(true),row));return true;};return content;
  }
  if (!current.editable) return settingsPage(card('当前连接',readings),
    current.iptv_reserved?card('有线上网',hint('电视专口与互联网共用 WAN。需要更改上网方式时，请先关闭电视专口。'),iptvLink()):
    card('有线上网',hint('当前 WAN 使用了自定义接口配置，Sios 会保留原有设置。'),
      integratedProfile()?null:settingRow('打开接口设置',luci+'admin/network/network','globe','LuCI')));
  const protocol = select('protocol',protocols,current.protocol);
  const guidance={
    dhcp:'上级路由器或光猫自动分配地址',
    pppoe:current.pppoe_supported?'使用运营商提供的宽带账号和密码':'当前设备缺少拨号组件',
    static:'使用分配给你的固定 IP、掩码和网关'
  };
  for(const option of protocol.options)option.dataset.description=guidance[option.value];
  if (!current.pppoe_supported) protocol.querySelector('option[value="pppoe"]').disabled = true;
  const input = (name,value,placeholder,extra={}) => el('input',{name,value:value || '',placeholder,autocapitalize:'off',spellcheck:false,...extra});
  const username = input('username',current.username,'运营商提供的宽带账号',{maxlength:128,autocomplete:'username'});
  const password = input('password','','请输入宽带密码',{type:'password',maxlength:128,autocomplete:'new-password','aria-label':'宽带密码'});
  const secretField=passwordField(password,'显示或隐藏宽带密码');
  const fields = {
    username:field('宽带账号',username),password:field('宽带密码',secretField),
    ipaddr:field('IP 地址',input('ipaddr',current.ipaddr,'例如 192.168.1.2',{inputmode:'decimal'})),
    netmask:field('子网掩码',input('netmask',current.netmask || '255.255.255.0','例如 255.255.255.0',{inputmode:'decimal'})),
    gateway:field('网关',input('gateway',current.gateway,'上游路由器地址',{inputmode:'decimal'})),
    dns:field('DNS',input('dns',current.dns,'多个 DNS 以空格分隔'))
  };
  const guide = el('div',{class:'setup-guide'}),guideTitle=el('small'),status = outlet();
  const instructions=el('details',{class:'advanced-fields wan-help'},el('summary',{},'连接教程',guideTitle),guide);
  const tag=select('vlan_enabled',{'false':'不使用','true':'使用'},String(current.vlan?.id!=null));
  const vid=input('vlan_id',current.vlan?.id,'1–4094',{type:'text',inputmode:'numeric',maxlength:4,pattern:'[1-9][0-9]{0,3}'});
  const vidField=field('VLAN ID',vid);
  const tagSection=formSection('运营商 VLAN','仅在运营商要求宽带接入携带 802.1Q 标签时开启。',field('使用 VLAN 标签',tag),vidField);
  const save = button('应用',()=>{}, {primary:true,submit:true});
  const review = button('核对最新配置',()=>apply(review,status,()=>updateWired(null,true)));review.hidden = true;
  const form = el('form',{class:'settings-form'},formSection('连接方式','根据上级设备或运营商提供的接入方式填写。',field('上网方式',protocol),...Object.values(fields),instructions),
    tagSection,
    hint('应用后 WAN/LAN 网口将设为 WAN。请从其他 LAN 口或 Wi-Fi 管理。'),
    el('div',{class:'form-buttons'},save,review),status);
  const baseline = value => ({protocol:value.protocol,username:value.username || '',password:'',ipaddr:value.ipaddr || '',
    netmask:value.netmask || '255.255.255.0',gateway:value.gateway || '',dns:value.dns || '',vlan_enabled:String(value.vlan?.id!=null),vlan_id:String(value.vlan?.id??'')});
  const tagNotice=hint('');tagSection.after(tagNotice);
  function paintTag(){const supported=!!latest.vlan?.supported,active=supported&&tag.value==='true';tagSection.hidden=!supported;tag.disabled=!supported;vidField.hidden=!active;vid.disabled=!active;vid.required=active;vid.setCustomValidity(active&&vid.value&&(!/^[1-9][0-9]{0,3}$/.test(vid.value)||+vid.value>4094)?'请输入 1 至 4094 的 VLAN ID。':'');tagNotice.textContent=supported?'':latest.vlan?.reason||'设备未提供运营商 VLAN 配置能力。';tagNotice.hidden=supported;}
  function paintGuide() {
    const ppp = protocol.value === 'pppoe', fixed = protocol.value === 'static';
    for (const [name,row] of Object.entries(fields)) {
      row.hidden = ['username','password'].includes(name) ? !ppp : !fixed;
      row.querySelector('input').required = !row.hidden;
    }
    const retain = latest.has_password && username.value === latest.username && latest.protocol === 'pppoe';
    password.required = ppp && !retain;
    password.placeholder = retain ? '留空沿用已保存的宽带密码' : '请输入宽带密码';
    if(guide.dataset.protocol===protocol.value)return;
    guide.dataset.protocol=protocol.value;guideTitle.textContent=ppp?'光猫桥接与宽带拨号':fixed?'固定地址与网关':'上级设备自动分配地址';
    const guides = {
      dhcp:['适合光猫或上级路由器已经拨号的场景。','将上级设备的 LAN 口连接到本机WAN/LAN 网口。','应用后设备将核对有线接口是否取得地址。'],
      pppoe:['适合光猫处于桥接模式，由本机拨号的场景。','将光猫的桥接上网口连接到本机WAN/LAN 网口；桥接方式可向运营商确认。','填写运营商提供的宽带账号和密码。应用后设备将核对拨号结果。'],
      static:['适合运营商或网络管理员提供固定地址的场景。','将上游网络接入本机WAN/LAN 网口，准备 IP、掩码、网关和 DNS。','按提供的参数填写，确认 WAN 与 LAN 不在同一子网后应用。']
    };
    guide.replaceChildren(el('ol',{},guides[protocol.value].map(text=>el('li',{},text))));
  }
  editableDraft(form,status,'wan',current.revision,async()=>{await updateWired(null,true);paintGuide();});
  form.dataset.operation = 'network';
  function unavailable(){return !latest.editable || (!latest.vlan?.supported && tag.value==='true') || (!latest.pppoe_supported && protocol.value==='pppoe');}
  form.refreshAvailability = ()=>{save.disabled = conflict || unavailable();review.hidden = !conflict;};
  conflict = hasDraftConflict(form);form.refreshAvailability();
  protocol.addEventListener('change',paintGuide);username.addEventListener('input',paintGuide);paintGuide();
  form.addEventListener('draftchange',()=>{paintTag();form.refreshAvailability();});tag.addEventListener('change',paintTag);vid.addEventListener('input',paintTag);paintTag();
  async function updateWired(value,manual=false) {
    value ||= await call('wired');
    readings.replaceChildren(runtime(value));
    const previous=latest;latest=value;paintTag();protocol.querySelector('option[value="pppoe"]').disabled=!value.pppoe_supported;
    form.refreshAvailability();
    if (value.revision === previous.revision && value.config_revision===previous.config_revision && value.vlan?.id===previous.vlan?.id && value.editable===previous.editable && value.pppoe_supported===previous.pppoe_supported && !!value.vlan?.supported===!!previous.vlan?.supported && !conflict) return true;
    if (hasFormDraft(form)) {
      conflict = true;form.refreshAvailability();
      status.textContent = '设备有线配置已变化，修改已保留，请先核对最新配置。';
      if (!manual || !await confirm('核对有线配置','设备当前使用'+(protocols[value.protocol] || value.protocol)+'。保留已编辑字段，更新其他参数。','保留修改并继续')) return false;
    }
    rebaseDraft(form,baseline(value),value.revision);
    if(unavailable()){conflict=true;form.refreshAvailability();status.textContent='当前接口不支持这份配置。草稿已保留，可放弃修改或待设备恢复后核对。';return false;}
    conflict = false;form.refreshAvailability();paintGuide();return true;
  }
  form.addEventListener('submit',async event=>{
    event.preventDefault();
    if (!form.reportValidity() || conflict || unavailable()) return;
    await apply(save,status,async()=>{
      const submitted={protocol:protocol.value,revision:latest.revision};
      for(const key of protocol.value==='pppoe'?['username','password']:protocol.value==='static'?['ipaddr','netmask','gateway','dns']:[])submitted[key]=form.elements.namedItem(key).value;
      if(latest.vlan?.supported)submitted.vlan_id=tag.value==='true'?vid.value:'';
      const controls=[...form.querySelectorAll('input,select')];controls.forEach(node=>node.disabled=true);
      try {
        if(await configure('wan',submitted,latest.config_revision||data.config_revision,status)) {
          latest=await call('wired');password.value='';secretField.hide();
          acceptDraft(form,latest.revision);readings.replaceChildren(runtime(latest));paintGuide();
          if (!latest.runtime?.up) status.textContent='有线接口尚未连接，请检查接线和上游参数。';
        }
      } finally {controls.forEach(node=>node.disabled=false);paintTag();form.refreshAvailability();}
    });
  });
  const screen = settingsPage(card(null,form));
  screen.updateWired = updateWired;
  return screen;
}


return {ports:portSettings,page:wiredSettings};
}

