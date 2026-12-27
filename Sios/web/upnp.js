import {card,el,field,hint,select,settingsPage,settingRow,statusList} from './ui.js';

const lineName=(id,dev)=>[id==='wan'?'有线 WAN':id,dev].filter(Boolean).join(' · ');
export function upnpPage(data,route,form){
  if(!data.supported)return settingsPage(card('UPnP 不可用',hint(data.reason||'未取得兼容的 miniupnpd 服务。'),settingRow('手动端口转发','#internet/firewall/forwarding','network')));
  const lines=data.lines||{},options=Object.fromEntries(Object.entries(lines).map(([id,dev])=>[id,lineName(id,dev)]));
  const canEnable=!!data.cidr&&Object.keys(lines).length>0;
  if(route.base.endsWith('/setup')){
    if(!canEnable&&!data.enabled)return settingsPage(card('暂无可用线路',hint(data.line_reason||'主 LAN 或 WAN 接口尚未就绪。')));
    const on=select('enabled',{'false':'关闭','true':'开启'},String(!!data.enabled));
    if(data.uplink&&!options[data.uplink])options[data.uplink]=lineName(data.uplink,'未就绪');
    const line=select('uplink',options,data.uplink||Object.keys(lines)[0]||'');
    const linkField=field('外部线路',line);
    const editor=form('upnp',data,[field('允许自动映射',on),linkField,hint('仅主 LAN 的应用可为自身申请 IPv4 端口 1024–65535。仅对所选上联生效，不随网络备份切换；更换线路前需先关闭映射。')],()=>on.value==='true'?{enabled:true,uplink:line.value}:{enabled:false},'internet/firewall/upnp');
    const sync=()=>{linkField.hidden=on.value!=='true';const disabled=linkField.hidden||!!data.enabled;if(line.disabled!==disabled)line.disabled=disabled;};
    on.addEventListener('change',sync);editor.addEventListener('draftchange',sync);sync();return settingsPage(card('映射策略',editor));
  }
  const leases=Array.isArray(data.leases)?data.leases:null;
  const entries=leases?.map(l=>{
    const until=l.expires?new Date(l.expires*1000):null;
    return el('li',{class:'upnp-lease'},el('strong',{},l.protocol+' · '+l.external),el('span',{},l.address+':'+l.internal),el('small',{},until?el('time',{datetime:until.toISOString()},(until<=Date.now()?'已过期 · ':'到期 · ')+until.toLocaleString('zh-CN')):'无固定期限'));
  });
  const policy=data.enabled||canEnable?card('访问控制',settingRow('映射策略','#internet/firewall/upnp/setup','port-mapping',data.enabled?'已开启':'已关闭','仅主 LAN · IPv4 高位端口')):card('暂无可用线路',hint(data.line_reason||'主 LAN 或 WAN 接口尚未就绪。'));
  return settingsPage(policy,
    card('运行状态',statusList([['服务',data.running===true?'运行中':data.running===false?'未运行':'未确认'],['运行核对',data.verified?'与配置一致':'未确认'],['外部线路',data.uplink?lineName(data.uplink,lines[data.uplink]):'未设置'],['主 LAN',data.cidr||'未确认']])),
    card('服务租约',entries?.length?el('ul',{class:'upnp-leases'},entries):hint(!data.enabled&&data.verified?'策略已关闭。':leases?'暂无租约记录。':'租约记录未确认。'),hint('UPnP 不能穿透运营商 CGNAT 或上级路由器的 NAT。')));
}
