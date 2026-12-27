import {el,button,card,field,formSection,hint,pageMessage,passwordField,select,settingRow,settingsPage,statusList,badge} from './ui.js';
import {hasDraftConflict,rebaseDraft} from './drafts.js';
import {servicePower} from './service-power.js';
import {ipv4Number,poolAddresses,poolOffsets} from './network-fields.js';
import {addressRecords,bindingMacs,clientMac,observedIp} from './client-address.js';
import {wifiInputErrors} from './validation.js';
import {ipv6Page} from './ipv6.js';
import {multiwanPage,aggregationPage,ddnsPage} from './uplink-pages.js';

import {wireguardPage} from './wireguard.js';
import {sqmPage} from './sqm.js';
import {upnpPage} from './upnp.js';
import {addressDirectory} from './address-directory.js';
import {multicastPage} from './multicast.js';
import {iptvPage} from './iptv.js';
import {lanVlanPage} from './lan-vlan.js';

import {shareWifi} from './wifi-share.js';
import {dnsPage} from './dns-pages.js';
import {networkModePage} from './network-mode.js';
import {linkPage} from './link-pages.js';
import {repeaterPage} from './repeater-page.js';

import {writable,supports} from './features.js';
export function routerPages({apply,configure,editableDraft,acceptDraft,render,confirm,getSnapshot,call,luci='/cgi-bin/luci/'}) {
  const directoryState={query:'',tab:'leases'};
  const input=(name,value='',extra={})=>el('input',{name,value:value??'',autocapitalize:'off',spellcheck:false,...extra});
  const empty=text=>el('div',{class:'list-empty'},hint(text));
  function form(kind,current,controls,read=()=>({}),target='') {
    const status=el('p',{class:'form-status',role:'status'}),save=button('应用',()=>{},{primary:true,submit:true});
    const review=button('核对最新配置',async()=>{
      if(await confirm('核对配置','设备配置已变化。保留已编辑字段，并以本次读取的配置为基线继续。','保留修改并继续')){
        rebaseDraft(node,baseline,current.revision);node.refreshAvailability();node.dispatchEvent(new Event('change',{bubbles:true}));
      }
    });
    const node=el('form',{class:'settings-form'},controls,el('div',{class:'form-buttons'},review,save),status);
    if(!writable(kind)){
      for(const input of node.elements)input.disabled=true;
      save.hidden=review.hidden=true;
      status.textContent='只读模式，当前设备或账号未开放此项配置。';
      node.refreshAvailability=()=>{};
      node.addEventListener('submit',event=>event.preventDefault());
      return node;
    }
    const baseline=Object.fromEntries([...node.elements].filter(n=>n.name).map(n=>[n.name,n.type==='checkbox'?n.checked:n.value]));
    editableDraft(node,status,kind+':'+(current.id||current.draftKey||''),current.revision,()=>render(true));
    node.dataset.operation='network';
    node.refreshAvailability=()=>{const conflict=hasDraftConflict(node);
      save.disabled=conflict || (kind==='timezone' && (!node.elements.zone.value || node.elements.zone.value===current.name));
      review.hidden=!conflict;
    };
    if(kind==='timezone')node.addEventListener('draftchange',()=>node.refreshAvailability());
    node.refreshAvailability();
    node.addEventListener('submit',event=>{
      event.preventDefault();if(hasDraftConflict(node)||!node.reportValidity())return;
      apply(save,status,async()=>{
        const values=Object.fromEntries(new FormData(node));
        const payload={...values,...read(values)};
        const fields=[...node.querySelectorAll('input,select,textarea')].filter(n=>!n.disabled);
        fields.forEach(n=>n.disabled=true);
        try{
          if(await configure(kind,payload,current.revision,status)){acceptDraft(node);if(target)location.hash=target;else await render(true);}
        }finally{fields.forEach(n=>n.disabled=false);node.refreshAvailability();}
      });
    });return node;
  }
  function page(kind,details,route={base:kind==='guest'?'wifi/guest':'internet/'+kind,params:new URLSearchParams()}) {
    if(details?.error||!details?.data)return settingsPage(pageMessage('暂时无法读取',details?.error||'设备未返回配置。',{tone:'error',action:button('重试',()=>render(true),{icon:'refresh-cw'})}));
    const data=details.data;
    if(kind==='dns' && route.base!=='internet/dns/upstream')return dnsPage(data,route,{form,remove,input,getSnapshot});
    if(kind==='network_mode')return networkModePage(data,route,{apply,configure,refresh:()=>render(true)});
    if(kind==='repeater')return repeaterPage(data,{apply,configure,call,refresh:()=>render(true)});
    if(['usb_tether','usb_output'].includes(kind))return linkPage(kind,data,form);
    if(kind==='multicast')return multicastPage(data,route,form);
    if(kind==='iptv')return iptvPage(data,route,form);
    if(kind==='lan_vlan')return lanVlanPage(data,route,form);
    if(route.base==='devices/dhcp')return dhcpLease(data);
    if(route.base==='internet/lan/bindings')return addressDirectory(data,directoryState,route.params.get('from')==='lan');
    const screen=kind==='upnp'?upnpPage(data,route,form):kind==='sqm'?sqmPage(data,route,form,{call,apply,refresh:()=>render(true)}):kind==='wireguard'?wireguardPage(data,route,form,()=>render(true),{apply,configure}):kind==='lan'?(route.base==='internet/lan/binding'?binding(data,route):lan(data,route))
      :kind==='multiwan'?multiwanPage(data,form,getSnapshot()?.link_features):kind==='aggregation'?aggregationPage(data,form,()=>render(true)):kind==='ddns'?ddnsPage(data,form):kind==='ipv6'?ipv6Page(data,route,form):kind==='dns'?dns(data):kind==='guest'?guest(data):firewall(data,route);
    if(supports('service_power')&&(kind==='ddns'||kind==='firewall'&&route.base==='internet/firewall')){
      const formNode=kind==='ddns'?screen.querySelector('form'):null;
      screen.prepend(servicePower(kind,data.service,{call,confirm,apply,onState:s=>{
        if(formNode){formNode.inert=s.boot===false;formNode.closest('.card').hidden=s.boot===false;}
      }}));
    }
    screen.refreshCurrent=()=>render(true);return screen;
  }
  function dns(data){
    if(!data.supported)return settingsPage(pageMessage('DNS 不可编辑',data.reason||'当前设备未提供兼容的 DNS 服务。'));
    const mode=select('mode',{automatic:'自动',manual:'手动'},data.mode);
    const servers=Array.from({length:3},(_,i)=>input('server'+i,data.servers?.[i],{
      autocomplete:'off',maxlength:45,required:i===0,placeholder:i===0?'IPv4 或 IPv6 地址':'选填'
    }));
    const upstream=formSection('上游服务器','填写 1 至 3 个 IP 地址，不填写域名、端口或路径。',
      ...servers.map((control,i)=>field('服务器 '+(i+1),control)));
    const editor=form('dns',data,[formSection('解析模式','自动模式由系统提供上游地址。手动模式仅使用下方填写的服务器。',field('模式',mode)),upstream,
      hint('此设置适用于使用本机 DNS 的设备。客户端自选的 DNS 与加密 DNS 由各自的设置管理。')],
      values=>({servers:mode.value==='manual'?servers.map(n=>values[n.name]?.trim()).filter(Boolean):[]}));
    const availability=()=>{
      upstream.hidden=mode.value!=='manual';
      servers.forEach(control=>control.disabled=upstream.hidden);
    };
    editor.addEventListener('change',availability);availability();
    return settingsPage(card(null,editor));
  }
  function leaseSelect(current) {
    const choices={'1h':'1 小时','6h':'6 小时','12h':'12 小时','24h':'1 天','48h':'2 天','168h':'7 天',infinite:'永久'};
    if(current&&!Object.hasOwn(choices,current))choices[current]='当前设置 · '+current;
    return select('leasetime',choices,current||'24h');
  }
  function dhcpLease(data){
    const control=leaseSelect(data.leasetime);
    return settingsPage(card('主 LAN · DHCPv4',data.enabled
      ?form('dhcp_lease',data,[field('默认租期',control),hint('新的租期在设备取得或续订地址时生效。')])
      :hint('主 LAN 的 DHCP 服务已关闭。'),
      settingRow('当前租约与固定地址','#internet/lan/bindings','network')));
  }
  function lan(data,route){
    const enabled=select('enabled',{'true':'开启','false':'关闭'},String(data.enabled));
    const address=input('ipaddr',data.ipaddr,{required:true,inputmode:'decimal'}),mask=input('netmask',data.netmask,{required:true,inputmode:'decimal'});
    const initial=poolAddresses(data),first=input('poolStart',initial.first,{required:true,inputmode:'decimal'}),last=input('poolEnd',initial.last,{required:true,inputmode:'decimal'});
    const lease=leaseSelect(data.leasetime);
    const dhcp=formSection('自动分配地址','设备连接后，由 DHCP 分配地址。关闭后需手动配置客户端。',field('DHCP 服务',enabled),
      field('起始 IP 地址',first),field('结束 IP 地址',last),field('租期',lease));
    const editor=form('lan',data,[formSection('路由器地址','修改后需要通过新的管理地址重新登录。',field('LAN 地址',address),field('子网掩码',mask)),dhcp],()=>{
      const offsets=enabled.value==='true'?poolOffsets(address.value,mask.value,first.value,last.value):{start:data.start,limit:data.limit};
      return {...offsets,leasetime:lease.value,enabled:enabled.value==='true'};
    });
    const availability=()=>{for(const control of [first,last,lease])control.disabled=enabled.value!=='true';};
    enabled.addEventListener('change',availability);editor.addEventListener('change',availability);availability();
    let suggested={...initial};
    const rebasePool=()=>{
      if(first.value!==suggested.first||last.value!==suggested.last)return;
      const next=poolAddresses({...data,ipaddr:address.value,netmask:mask.value});
      if(next.first){first.value=next.first;last.value=next.last;suggested=next;first.dispatchEvent(new Event('input',{bubbles:true}));}
    };address.addEventListener('change',rebasePool);mask.addEventListener('change',rebasePool);
    const fromRepeater=route.params.get('from')==='repeater';
    const suggestedAddress=route.params.get('address')||'';
    const useAddress=fromRepeater&&data.netmask==='255.255.255.0'&&ipv4Number(suggestedAddress)!==null&&suggestedAddress!==data.ipaddr
      ?button('填入 '+suggestedAddress,()=>{
        address.value=suggestedAddress;
        address.dispatchEvent(new Event('change',{bubbles:true}));
        address.focus();
      }):null;
    const recovery=fromRepeater?card('解决中继网段冲突',hint('将 LAN 改到与上游不同的网段。应用后请重新连接，打开新管理地址，再回到 Wi-Fi 中继。'),useAddress):null;
    return settingsPage(recovery,card(null,editor),card('设备地址',settingRow('地址绑定与租约','#internet/lan/bindings?from=lan','network',Array.isArray(data.bindings)?data.bindings.length+' 项绑定':'绑定数未知','为常用设备保留固定地址')),
      hint('此处管理 IPv4；已有 IPv6 设置保持不变。'));
  }
  function binding(data,route){
    const id=route.params.get('id'),device=route.params.get('device');
    const rec=addressRecords(data,device),mac=clientMac(device),fromClient=route.params.get('from')==='devices';
    const clients=(getSnapshot()?.lan?.devices||[]).filter(r=>mac&&clientMac(r.mac)===mac);
    if(device&&(!mac||!rec.bindings||rec.bindings.length>1||fromClient&&(clients.length!==1||clients[0].stale||getSnapshot()?.lan?.stale)))return settingsPage(card('无法确认设备绑定',hint('设备标识不唯一、已过期或无法读取。请返回列表核对。')));
    const known=id?(data.bindings||[]).find(r=>r.id===id):rec.bindings?.[0];
    const lease=rec.leases.length===1?rec.leases[0]:null,client=clients.length===1?clients[0]:null;
    if(id&&device&&known!==rec.bindings?.[0])return settingsPage(card('绑定已变化',hint('此项绑定不再对应刚才的设备，请返回核对。')));
    if(id&&!known)return settingsPage(card('绑定已不存在',hint('设备配置可能已变化，请返回列表。'),settingRow('返回地址列表','#'+route.parent,'chevron-right')));
    const row=known||{name:lease?.name||client?.hostname||client?.name,mac:mac||'',ipaddr:lease?.ipaddr||(client&&observedIp(client))||''};
    const hostname=row.name||'',validHostname=/^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/i.test(hostname);
    const target=route.parent;
    const editor=form('binding',{...row,id:known?.id,draftKey:device||'new',revision:data.revision},[
      formSection('设备标识','固定 IP 应位于 LAN 子网内。多个 MAC 可用于同一台设备的不同网卡，请用空格隔开。',
        field('主机名',input('name',known?hostname:validHostname?hostname:'',{maxlength:63,pattern:'[A-Za-z0-9]([A-Za-z0-9\\-]{0,61}[A-Za-z0-9])?',title:'仅使用英文字母、数字和中间的连字符',placeholder:'可选，例如 laptop'})),
        field('MAC 地址',input('mac',bindingMacs(row).join(' '),{required:true,maxlength:143,placeholder:'02:11:22:33:44:55'})),
        field('固定 IP 地址',input('ipaddr',row.ipaddr,{required:true,inputmode:'decimal'})))
    ],()=>({id:known?.id||''}),target);
    return settingsPage(card(known?'编辑固定地址':'新增固定地址',editor),known?card('删除绑定',hint('删除后，设备重新获取地址时将使用 DHCP 地址池。'),remove('binding',known,data,target)):null);
  }
  function remove(kind,row,data,target,context={}){
    const status=el('p',{class:'form-status',role:'status'});
    const action=button('删除这项配置',()=>apply(action,status,async()=>{
      if(await configure(kind,{id:row.id,kind:row.kind,remove:true,...context},data.revision,status)){if(target)location.hash=target;else await render(true);}
    }),{danger:true});return el('div',{class:'remove-config','data-operation':'network'},action,status);
  }
  function guest(data){
    if(!data.supported)return settingsPage(card('访客网络暂不可用',hint(data.reason)));
    const enabled=select('enabled',{'true':'开启','false':'关闭'},String(data.enabled));
    const password=input('key','',{type:'password',autocomplete:'new-password',maxlength:63,'aria-label':'访客密码','aria-describedby':'guest-key-help'});
    const secret=passwordField(password,'显示或隐藏访客密码');
    const ssid=input('ssid',data.ssid,{required:true,maxlength:32,'aria-describedby':'guest-ssid-help'});
    const nameHelp=el('p',{id:'guest-ssid-help',class:'field-guidance'}),keyHelp=el('p',{id:'guest-key-help',class:'field-guidance'});
    const bands=el('fieldset',{class:'band-options'},el('legend',{},'可用频段'));
    for(const band of [...new Set(data.available_bands||[])])bands.append(el('label',{class:'check-label'},el('input',{type:'checkbox',name:'band_'+band,value:band,checked:data.bands?.includes(band)}),el('span',{},({'2g':'2.4 GHz','5g':'5 GHz'})[band]||band)));
    const advanced=el('details',{class:'advanced-fields'},el('summary',{},'高级设置',el('small',{},'独立子网')),
      field('访客网关',input('ipaddr',data.ipaddr,{required:true,inputmode:'decimal'})),hint('独立 /24 子网，网关以 .1 结尾，不能与主网络重叠。'));
    const toggles=[...bands.querySelectorAll('input')];
    if(!toggles.length)bands.append(hint('没有可单独识别且已启用的 2.4 GHz 或 5 GHz 无线电。'));
    const chooseBands=()=>toggles.filter(n=>n.checked).map(n=>n.value);
    const access=formSection('访客 Wi-Fi',null,bands,field('访客 Wi-Fi 名称',ssid),nameHelp,field('访客密码',secret),keyHelp);
    const editor=form('guest',data,[field('访客网络',enabled),access,advanced],()=>({enabled:enabled.value==='true',bands:chooseBands()}));
    editor.classList.add('guest-editor');
    const save=editor.querySelector('button[type="submit"]');
    const refreshBase=editor.refreshAvailability;
    editor.refreshAvailability=()=>{
      refreshBase();
      const unchangedOff=enabled.value==='false'&&data.enabled===false;
      save.hidden=unchangedOff;
      save.disabled=save.disabled||unchangedOff;
    };
    const savedBands=new Set(data.password_bands||(data.has_password?data.bands:[]));
    function syncGuest(){
      const on=enabled.value==='true',selected=chooseBands();access.hidden=advanced.hidden=!on;
      if(!on&&password.type==='text')secret.hide();
      for(const control of editor.querySelectorAll('input'))control.disabled=!on;
      const needsKey=selected.some(b=>!savedBands.has(b));password.required=on&&needsKey;
      password.placeholder=!selected.length?'先选择访客频段':needsKey?'设置访客密码':'留空沿用已保存密码';
      const errors=wifiInputErrors({ssid:ssid.value,key:password.value,security:'psk2',previousSecurity:needsKey?'':'psk2'});
      ssid.setCustomValidity(on?errors.ssid:'');password.setCustomValidity(on?errors.key:'');
      ssid.setAttribute('aria-invalid',String(on&&!!errors.ssid));password.setAttribute('aria-invalid',String(on&&!!password.value&&!!errors.key));
      nameHelp.textContent=errors.ssid;nameHelp.hidden=!errors.ssid;
      keyHelp.textContent=password.value&&errors.key?errors.key:needsKey?'所选频段需要设置 8 至 63 字节的密码。':selected.length?'留空使用所选频段各自保存的密码。':'选择频段后可设置访客密码。';
      toggles[0]?.setCustomValidity(on&&!selected.length?'请选择至少一个访客频段。':'');
      const blocked=on&&!toggles.length;enabled.setCustomValidity(blocked?'请先启用支持的无线电。':'');
      editor.refreshAvailability();
    }
    editor.addEventListener('input',syncGuest);editor.addEventListener('change',syncGuest);syncGuest();
    const shareBands=[...new Set(data.bands||[])].filter(band=>['2g','5g'].includes(band)&&savedBands.has(band));
    const sharing=data.enabled&&shareBands.length?card('访客入网码',shareBands.map(band=>shareWifi(
      (band==='2g'?'2.4 GHz':'5 GHz')+' 访客入网码',()=>({section:'sios_guest_'+band,revision:data.revision})))):null;
    const reserved=(data.reserved_bands||[]).map(band=>({'2g':'2.4 GHz','5g':'5 GHz'})[band]).filter(Boolean);
    return settingsPage(sharing,card('访客接入',reserved.length?hint(`${reserved.join('、')} 正用于 Wi-Fi 中继，暂不分发访客 Wi-Fi。`):null,editor),card('启用后的访问策略',statusList([['互联网','允许'],['主网络与管理页面','隔离'],['访客之间','隔离'],['IPv6','关闭']]),
      hint('以上为配置策略。应用后请使用访客设备核对实际连接与隔离结果。')));
  }
  function firewall(data,route){
    if(!data.supported)return settingsPage(card('防火墙暂不可用',hint('当前设备需要安装并使用 firewall4。')));
    if(route.base==='internet/firewall/edit')return rule(data,route);
    if(route.base==='internet/firewall'){
      const foreign=(data.rules||[]).filter(r=>!r.managed);
      const directory=settingsPage(card('访问内网设备',settingRow('端口转发','#internet/firewall/forwarding','network','','手动指定外部端口和目标设备'),
        settingRow('自动端口映射','#internet/firewall/upnp','port-mapping','UPnP','由主网络的应用申请临时端口')),
        card('访问路由器本机',settingRow('路由器入站规则','#internet/firewall/input','firewall-shield','','允许指定来源访问本机服务')));
      directory.classList.add('settings-directory');
      if(foreign.length){
        const inventory=card(null,el('details',{class:'advanced-fields firewall-inventory'},
          el('summary',{},'其他服务管理的规则',el('small',{},foreign.length+' 项 · 只读')),
          foreign.map(r=>el('div',{class:'readonly-rule'},el('strong',{},r.name||r.id),badge(r.enabled?'启用':'停用')))));
        inventory.classList.add('directory-wide');directory.append(inventory);
      }
      return directory;
    }
    const kind=route.base.endsWith('/input')?'rule':'redirect',rows=(data.rules||[]).filter(r=>r.managed&&r.kind===kind);
    return settingsPage(el('div',{class:'list-toolbar'},hint(kind==='rule'?'仅开放路由器本机端口，必须限定访问来源。':'将 WAN 收到的 IPv4 连接转发至指定内网设备。'),
      el('a',{class:'btn btn-primary',href:'#internet/firewall/edit?'+new URLSearchParams({kind})},'新增规则')),
      card(null,rows.length?rows.map(r=>settingRow(r.name||r.id,'#internet/firewall/edit?'+new URLSearchParams({kind,id:r.id}),kind==='rule'?'firewall-shield':'network',r.enabled?'已启用':'已停用',
        (Array.isArray(r.proto)?r.proto.join(' / '):r.proto||'TCP').toUpperCase()+' · '+r.port+(kind==='redirect'?' → '+r.ipaddr+':'+r.target_port:' · 来源 '+r.source))):empty('尚无规则。')));
  }
  function rule(data,route){
    const id=route.params.get('id'),kind=route.params.get('kind')==='rule'?'rule':'redirect';
    const existing=(data.rules||[]).find(r=>r.id===id&&r.managed&&r.kind===kind);
    if(id&&!existing)return settingsPage(card('规则不可编辑',hint('规则已删除或由其他服务管理。请返回列表重新选择。')));
    const row=existing||{enabled:true},proto=select('proto',{tcp:'TCP',udp:'UDP','tcp udp':'TCP + UDP'},Array.isArray(row.proto)?row.proto.join(' '):row.proto||'tcp');
    const enabled=select('enabled',{'true':'启用','false':'停用'},String(row.enabled));
    const target='internet/firewall/'+(kind==='rule'?'input':'forwarding');
    const editor=form('firewall',{...row,draftKey:kind,revision:data.revision},[
      formSection('规则',null,field('名称',input('name',row.name,{required:true,maxlength:64,placeholder:kind==='rule'?'例如 远程管理':'例如 家庭 NAS'})),field('规则状态',enabled),field('协议',proto)),
      formSection('外部访问',kind==='rule'?'只允许以下地址访问路由器本机。':'来源留空表示任意外部 IPv4 地址。',
        field('来源 IPv4 / 网段',input('source',row.source,{required:kind==='rule',placeholder:'例如 198.51.100.10/32'})),
        field('外部端口',input('port',row.port,{required:true,placeholder:'例如 443 或 8000-8010'}))),
      kind==='redirect'?formSection('内网设备','目标必须位于 LAN，端口范围长度需一致。',
        field('内网目标地址',input('ipaddr',row.ipaddr,{required:true,inputmode:'decimal'})),
        field('内网目标端口',input('target_port',row.target_port,{required:true,placeholder:'例如 443 或 8000-8010'}))):null
    ],()=>({id:row.id||'',kind,enabled:enabled.value==='true'}),target);
    return settingsPage(card(kind==='rule'?'路由器入站规则':'IPv4 端口转发',editor),hint('外部访问还需要 WAN 地址可达；保存规则不代表已验证公网可访问。'),
      row.id?card('删除规则',remove('firewall',row,data,target)):null);
  }
  return {page,form,clear(){Object.assign(directoryState,{query:'',tab:'leases'});}};
}
