import {signalBars} from './signal-bars.js';
import {operationNotice} from './operation-notice.js';
import {el,icon,card,settingsPage,settingRow,statusList,hint,select,badge,iconButton,button,field} from './ui.js';
import {clientKind,clientPlatform,clientPlatforms,clientState,integratedProfile} from './display.js';
import {patchReadings} from './readings.js';

import {addressRecords,bindingMacs,clientMac,deviceKey,observedIp,observedIps,leaseRemaining,nameTarget} from './client-address.js';
import {ipv4Number,subnet} from './network-fields.js';
import {clientAccessPage} from './client-access.js';

const clientGlyphs={windows:'client-windows',android:'client-android',ios:'client-phone','apple-mobile':'client-phone',ipados:'client-tablet',macos:'client-mac',other:'client-peripheral',wired:'ethernet-port',usb:'usb',wifi:'wifi',unknown:'monitor-smartphone'};
const kinds={wifi:'无线',wired:'有线',usb:'USB 供网',unknown:'连接方式未知'};
const usbProtocols={ncm:'CDC-NCM',ecm:'CDC-ECM',rndis:'RNDIS'};
const bandNames={'2g':'2.4 GHz','5g':'5 GHz','6g':'6 GHz'};
function wifiLinks(row) {
  if(clientKind(row)!=='wifi' || row.stale || row.online===false)return [];
  return (Array.isArray(row.wifiLinks)?row.wifiLinks:[row])
    .filter(link=>link && Object.hasOwn(bandNames,link.band));
}
function wifiLevel(row) {
  let best=-Infinity;
  for(const {signalDbm} of wifiLinks(row)){
    if(Number.isFinite(signalDbm) && signalDbm<0 && signalDbm>=-127)best=Math.max(best,signalDbm);
  }
  return best===-Infinity?0:best>=-55?4:best>=-65?3:best>=-75?2:1;
}
const linkRate=n=>Number.isFinite(n)&&n>0?n.toLocaleString('zh-CN',{maximumFractionDigits:1})+' Mbps':'未上报';
function wifiDetails(row) {
  if(clientKind(row)!=='wifi')return [];
  const details=[['设备型号',row.deviceModel?row.deviceModel+'（指纹识别）':'未识别']];
  const links=wifiLinks(row);
  for(const link of links) {
    const prefix=links.length>1?bandNames[link.band]+' · ':'';
    if(link.frequencyMHz)details.push([prefix+'当前频率',link.frequencyMHz+' MHz']);
    details.push([prefix+'上行链路速率',linkRate(link.upMbps)],[prefix+'下行链路速率',linkRate(link.downMbps)]);
  }
  return details;
}
function deviceTitle(row) {
  if(row.name || row.hostname)return row.name || row.hostname;
  if(clientKind(row)!=='wifi')return '未命名设备';
  const family={'apple-mobile':'Apple 移动设备',ios:'iPhone',ipados:'iPad',macos:'Mac',android:'Android 设备',windows:'Windows 设备'};
  const label=row.deviceModel || (clientPlatform(row)&&family[row.devicePlatform]) || '无线设备';
  const suffix=clientMac(row.mac)?.replace(/:/g,'').slice(-4).toUpperCase();
  return suffix?label+' · '+suffix:label;
}
const connectionLabel=(row,kind)=>kind==='usb'&&Object.hasOwn(usbProtocols,row.usbProtocol)
  ? kinds.usb+' · '+usbProtocols[row.usbProtocol] : kind==='wifi' ? [...new Set(wifiLinks(row).map(link=>bandNames[link.band]))].join(' + ') || kinds.wifi : kinds[kind];
const nameSources={alias:'手动设置',binding:'静态租约',reported:'设备记录',dhcpv4:'DHCPv4',dhcpv6:'DHCPv6',mdns:'局域网发现（mDNS）'};
function clientSymbol(type){
  return el('span',{class:'client-symbol','data-device-kind':type,'aria-hidden':'true'},icon(clientGlyphs[type]));
}
const clientSymbolKind=(row,kind)=>clientPlatform(row)?row.devicePlatform:kind;
const platformSource={manual:'手动标注',ufp:'OpenWrt 设备指纹','dhcp-fingerprint':'DHCP 指纹','dhcp-hostname':'DHCP 指纹与设备名称'};
const platformReading=row=>{
  const label=clientPlatform(row);
  if(!label)return '未识别';
  return label+'（'+platformSource[row.devicePlatformSource]+'）';
};

export function devicePages({physicalPortReadings,refresh,apply,configure,reload,call}){
  const retained={query:'',kind:'all'};
  const live=lan=>Array.isArray(lan?.devices)&&!lan.stale?lan.devices.filter(r=>!r.stale&&clientState(r)==='online'):[];
  const nameOf=deviceTitle;
  const nameSource=row=>nameSources[row.nameSource] || (clientKind(row)==='wifi'?'自动显示名称':'未获取到名称');
  function stateBadge(row,stale,level=wifiLevel(row)){
    const state=clientState(row), online=!stale && state==='online';
    const status=badge('在线',online?'good':'');
    if(online && level){
      status.classList.add('client-signal');
      status.prepend(signalBars(level,'无线信号 '+level+' 格，共 4 格'));
    }
    return status;
  }
  function addressCard(row,stale,detail,lan){
    const mac=clientMac(row.mac),data=detail?.data,{bindings,leases,leaseComplete}=addressRecords(data,mac);
    if(!mac)return card('地址分配',hint('设备未报告有效的单播 MAC 地址，无法核对租约或固定地址。'));
    const section=card('地址分配'),heading=section.querySelector('.card-header'),body=section.querySelector('.group');
    heading.classList.add('client-address-heading');heading.append(el('div',{},detail?.stamp?el('small',{},'读取于 '+detail.stamp):null,iconButton('刷新地址记录','refresh-cw',refresh)));
    if(!bindings){body.append(hint(detail?.error||'暂时无法读取地址配置。'));return section;}
    const known=bindings[0],shared=known&&bindingMacs(known).length>1,duplicate=bindings.length>1,addr=observedIp(row);
    const observed=observedIps(row);
    const leaseReadings=[...new Set(leases.map(r=>[r.ipaddr,leaseRemaining(r.expires)].filter(Boolean).join(' · ')))];
    let outside=false;
    try{const ip=ipv4Number(addr),lan=subnet(data.ipaddr,data.netmask);outside=ip!=null&&(ip<=lan.network||ip>=lan.broadcast||ip===lan.address);}catch{outside=true;}
    const conflict=known?.ipaddr&&observed.length&&!observed.includes(known.ipaddr)&&!duplicate;
    const qs=new URLSearchParams({device:mac,from:'devices'});if(known?.id)qs.set('id',known.id);
    const action=duplicate?hint('多条绑定包含此 MAC 地址，无法确定应编辑哪一项。'):
      stale?hint('客户端读数已过期，暂不从这条记录更改绑定。'):
      !known&&outside?hint('当前地址不在可绑定的主 LAN 主机地址范围内。'):
      settingRow(shared?'查看共享绑定':known?'编辑固定地址':'设置固定地址','#internet/lan/binding?'+qs,'network','',shared?'多个 MAC 共用 · 只读':'');
    body.append(statusList([['DHCP 租约',leaseReadings.length?el('div',{},leaseReadings.map(text=>el('div',{},text.replace(' · ',' · 剩余 ').replace('剩余 永久租约','永久租约').replace('剩余 已到期','已到期')))):leaseComplete?'没有匹配的租约':'无法确认'],['设备上报 IPv4',observed.join('、')||'—'],['固定地址',duplicate?'绑定冲突':known?.ipaddr||(known?'未指定 IPv4':'未设置')]]));
    if(!leaseComplete&&leaseReadings.length)body.append(hint('租约来源不完整，仅列出已读取记录。'));
    if(conflict)body.append(hint('固定地址与设备上报的地址不同。'));
    body.append(action);
    if(data.local_dns){
      const local=data.local_dns,target=nameTarget(lan,mac,data.ipaddr,data.netmask);
      if(!local.supported || target.reason){
        body.append(statusList([['局域网名称',local.reason||target.reason||'当前不可用']]));
      }else{
        const matching=(local.records||[]).filter(record=>record.ip===target.address);
        const link=id=>'#internet/dns/local/edit?'+new URLSearchParams({...(id?{id}:{}),device:mac,from:'devices'});
        for(const record of matching){
          const name=Array.isArray(record.name)?record.name.join('、'):record.name;
          body.append(record.managed?settingRow(name,link(record.id),'globe','','局域网名称'):statusList([['局域网名称 · 只读',name||'名称未知']]));
        }
        body.append(settingRow(matching.length?'添加其他名称':'设置局域网名称',link(),'globe','',matching.length?'':'例如 nas.'+local.zone));
      }
    }
    return section;
  }
  function page(data,details,route){
    if(['devices/access','devices/paused'].includes(route.base))return clientAccessPage({details,overview:data,route,apply,configure,reload});
    let current=data?.lan;
    if(route.base==='devices/name' && integratedProfile()){
      const mac=clientMac(route.params.get('device'));
      const matches=Array.isArray(current?.devices)?live(current).filter(row=>mac&&clientMac(row.mac)===mac):[];
      if(matches.length!==1)return settingsPage(card('设备暂不可用',hint('请返回设备列表刷新后再试。')));
      const row=matches[0];
      const name=el('input',{type:'text',name:'alias',maxlength:80,autocomplete:'off',
        placeholder:'例如 客厅手机',value:row.nameSource==='alias'?row.name:''});
      const settingsNotice=operationNotice();
      const save=button('保存',()=>{},{primary:true,submit:true});
      const form=el('form',{class:'settings-form',onsubmit:async event=>{
        event.preventDefault();
        if(save.disabled)return;
        const alias=name.value.trim();
        save.disabled=name.disabled=true;
        settingsNotice.pending();
        try {
          const result=await call('client_alias_set',{mac,alias});
          if(result?.alias!==(alias||null))throw new Error('保存结果未确认，请返回设备详情核对。');
          settingsNotice.success();
          if(form.isConnected)location.hash='#devices/client?'+new URLSearchParams({device:mac});
        } catch(error) {
          settingsNotice.show('error','设置失败',{detail:error.message});
        } finally {
          save.disabled=name.disabled=false;
        }
      }},field('显示名称',name),hint('名称随当前 MAC 地址保存。留空恢复自动识别。'),save);
      const screen=settingsPage(card('显示名称',statusList([['当前名称',nameOf(row)],['名称来源',nameSource(row)]]),form));
      screen.updateOverview=()=>{};
      return screen;
    }
    if(route.base==='devices/platform'){
      const mac=clientMac(route.params.get('device'));
      const find=lan=>mac&&Array.isArray(lan?.devices)?live(lan).filter(row=>clientMac(row.mac)===mac):[];
      const matches=find(current);
      if(matches.length!==1)return settingsPage(card('设备暂不可用',hint('请返回设备列表刷新后再试。')));
      const row=matches[0],control=select('platform',{auto:'自动识别',...clientPlatforms},
        row.devicePlatformSource==='manual'&&clientPlatform(row)?row.devicePlatform:'auto');
      const settingsNotice=operationNotice();
      const save=button('保存',()=>{},{primary:true,submit:true});
      const form=el('form',{class:'settings-form client-platform-form',onsubmit:async event=>{
        event.preventDefault();
        if(save.disabled)return;
        const selected=control.value;
        save.disabled=true;control.disabled=true;settingsNotice.pending();
        try{
          const result=await call('client_platform_set',{mac,platform:selected});
          if(result?.platform!==selected)throw new Error('保存结果未确认，请返回设备详情核对。');
          settingsNotice.success();
          if(form.isConnected)location.hash='#devices/client?'+new URLSearchParams({device:mac});
        }catch(error){
          settingsNotice.show(error.code==='offline'?'warning':'error',error.code==='offline'?'设置结果尚未确认':'设置失败',{detail:error.message});
        }finally{control.disabled=false;save.disabled=false;}
      }},field('设备系统',control),save);
      const screen=settingsPage(card(nameOf(row),statusList([['当前显示',platformReading(row)]]),
        hint('手动标注跟随设备当前的 MAC 地址。'),form));
      screen.updateOverview=()=>{};
      return screen;
    }
    if(route.base==='devices/client'){
      const raw=route.params.get('device'),key=clientMac(raw)||raw,frame=settingsPage();
      const stamp=d=>({...d,stamp:d?.data?new Date().toLocaleTimeString('zh-CN',{hour12:false}):''});let detail=stamp(details);
      function paint(value){
        const matches=key&&Array.isArray(value?.devices)?live(value).filter(row=>deviceKey(row)===key):[];
        if(matches.length!==1){frame.replaceChildren(card('设备暂不可用',hint(matches.length?'无法仅凭当前标识区分这些设备。':!Array.isArray(value?.devices)||value.stale?'客户端读数不可用，无法核对这台设备。':'此设备已断开连接。')));return;}
        const row=matches[0],stale=value.stale||row.stale,kind=clientKind(row),mac=clientMac(row.mac);
        const identity=el('div',{class:'client-identity'},clientSymbol(clientSymbolKind(row,kind)),el('div',{class:'device-name'},el('h2',{},nameOf(row)),el('p',{},connectionLabel(row,kind))),stateBadge(row,stale));
        const connection=card('连接信息',identity,statusList([...(integratedProfile()?[['名称来源',nameSource(row)]]:[]),['设备系统',platformReading(row)],...wifiDetails(row),[stale?'最后上报地址':'上报地址',observedIp(row)||'未报告'],['MAC 地址',row.mac||'未报告']]),
          mac&&integratedProfile()?settingRow('设置显示名称','#devices/name?'+new URLSearchParams({device:mac}),'square-pen'):null,
          mac?settingRow('更正设备系统','#devices/platform?'+new URLSearchParams({device:mac}),'monitor-smartphone'):null);
        connection.classList.add('client-connection');
        const next=settingsPage(connection,addressCard(row,stale,detail,value),clientMac(row.mac)?card('访问管理',settingRow('互联网访问','#devices/access?'+new URLSearchParams({device:clientMac(row.mac)}),'globe','','暂停或恢复这台设备上网')):null);
        next.classList.add('client-detail');
        patchReadings(frame,next);
      }paint(current);frame.updateOverview=(next,fresh,error)=>{if(fresh||error)detail=stamp({data:fresh,error});paint(next.lan);};return frame;
    }
    if(route.base==='devices/ports'){
      const physicalPorts=card('各端口链路',physicalPortReadings(data));physicalPorts.id='physical-ports';
      const portMode=data?.uplink?.port_mode;
      const modes={wan:'WAN',lan:'LAN',auto:'自动识别'};
      const config=card('端口配置',
        Object.hasOwn(modes,portMode)?settingRow('WAN/LAN 工作方式','#internet/ports?from=devices','ethernet-port',modes[portMode],'选择 WAN、LAN 或自动识别'):null,
        data?.wan?.access_point?null:settingRow('网络备份','#internet/multiwan?from=devices','wan-failover','','主备顺序与故障切换'),
        data?.wan?.access_point?null:settingRow('IPTV 专口','#internet/iptv?from=devices','iptv-screen','','配置机顶盒端口与电视 VLAN'));
      const screen=settingsPage(physicalPorts,config.querySelector('.setting-row')?config:null);
      screen.classList.add('device-ports');return screen;
    }
    const search=el('input',{type:'search',name:'client-search',value:retained.query,placeholder:'搜索名称、型号、系统、IP 或 MAC','aria-label':'搜索设备'});
    const filter=select('client-filter',{all:'全部连接方式',wifi:'无线',wired:'有线',usb:'USB 供网',unknown:'连接方式未知'},retained.kind);filter.setAttribute('aria-label','连接方式');
    const readings=el('div',{class:'device-list'}),cache=new Map();
    const summary=el('span',{role:'status'});
    const toolbar=el('form',{class:'client-filters',onsubmit:event=>event.preventDefault()},search,filter);
    function paint(){
      const available=Array.isArray(current?.devices)&&!current.stale,list=live(current);
      const counts=new Map();for(const row of list){const key=deviceKey(row);counts.set(key,(counts.get(key)||0)+1);}
      const query=search.value.trim().toLocaleLowerCase();retained.query=search.value;retained.kind=filter.value;
      const filtered=list.filter(r=>(filter.value==='all'||clientKind(r)===filter.value)&&[nameOf(r),r.hostname,r.deviceModel,connectionLabel(r,clientKind(r)),clientPlatform(r),observedIp(r),r.mac].some(v=>String(v||'').toLocaleLowerCase().includes(query)));
      const rows=filtered;
      summary.textContent=available?'已接入设备 · '+list.length+' 台':'已接入设备';
      const kept=new Set(),occurrences=new Map(),focused=document.activeElement;let cursor=readings.firstElementChild;
      for(const row of rows){
        const key=deviceKey(row),link=!!key&&counts.get(key)===1,idx=occurrences.get(key)||0;occurrences.set(key,idx+1);
        const id=JSON.stringify([key,idx,link]),kind=clientKind(row),name=nameOf(row),ip=observedIp(row)||row.mac||'地址未报告',stale=!!(current?.stale||row.stale),state=clientState(row);
        const platform=clientPlatform(row),source=row.devicePlatformSource;
        const platformNote=source==='manual'?'（手动）':'';
        const lease=stale?'':leaseRemaining(row.dhcpLeaseExpires);
        const descriptor=[row.deviceModel && (row.name||row.hostname)?row.deviceModel:'',connectionLabel(row,kind),platform?platform+platformNote:'',ip,lease?(lease==='永久租约'?lease:'租约 '+lease):''].filter(Boolean).join(' · '),symbol=clientSymbolKind(row,kind);
        const level=wifiLevel(row),sig=JSON.stringify([name,descriptor,symbol,stale,state,row.idle,level]);let entry=cache.get(id);
        if(!entry||entry.sig!==sig){const next=el(link?'a':'div',{class:'device-row',href:link?'#devices/client?'+new URLSearchParams({device:key}):null,'data-reading-key':key},
          clientSymbol(symbol),el('div',{class:'device-name'},el('strong',{},name),el('p',{class:'muted'},descriptor)),stateBadge(row,stale,level),link?icon('chevron-right'):null);
          if(entry)patchReadings(entry.node,next);else entry={node:next};entry.sig=sig;cache.set(id,entry);}
        kept.add(id);if(entry.node!==cursor)readings.insertBefore(entry.node,cursor);cursor=entry.node.nextElementSibling;
      }
      for(const [id,entry] of cache)if(!kept.has(id)){entry.node.remove();cache.delete(id);}
      const empty=readings.querySelector('.list-empty');if(rows.length)empty?.remove();else{
        const message=!available?'客户端信息暂不可用。':list.length?'没有匹配的设备。':'当前没有已连接的设备。';
        if(empty)empty.firstChild.textContent=message;else readings.append(el('div',{class:'list-empty'},hint(message)));
      }
      if(focused?.matches('a.device-row')&&document.activeElement!==focused)(focused.isConnected?focused:search).focus({preventScroll:true});
    }
    search.addEventListener('input',paint);filter.addEventListener('change',paint);paint();
    const status=card(summary,toolbar,readings);status.id='client-status';
    const screen=settingsPage(status,card('设备管理',data?.wan?.access_point?null:settingRow('DHCP 租约设置','#devices/dhcp','network','','设置主 LAN 的 IPv4 租期'),settingRow('已暂停的设备','#devices/paused','globe','','查看限制或恢复上网'),settingRow('物理网口','#devices/ports','ethernet-port','','查看链路状态与协商速率')));
    screen.classList.add('devices-page');screen.updateOverview=next=>{current=next.lan;paint();};return screen;
  }
  return {page,clear(){Object.assign(retained,{query:'',kind:'all'});}};
}
