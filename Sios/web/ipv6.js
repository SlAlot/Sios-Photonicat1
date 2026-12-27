import {el,card,field,formSection,hint,select,settingRow,settingsPage,statusList} from './ui.js';

const base='internet/ipv6',lanModes={slaac:'自动配置（SLAAC）',mixed:'SLAAC 与 DHCPv6',off:'不分配'};
const requestName=value=>value==null||value===''?'未知':value==='auto'?'自动':value==='no'?'不请求':'/'+value;

export function ipv6Page(data,route,form){
  const {wan={},lan={}}=data;
  if(route.base===base+'/wan'){
    if(!wan.request&&!wan.reason)return settingsPage(card('有线前缀请求',hint('设备未提供当前配置。')));
    if(wan.reason)return settingsPage(card('有线前缀请求不可编辑',hint(wan.reason)));
    const choices={auto:'自动',no:'不请求'};
    for(const n of [...new Set(['48','56','60','64',wan.request])])if(/^\d+$/.test(n))choices[n]='/'+n;
    const control=select('request',choices,wan.request);
    return settingsPage(card(null,form('ipv6_wan',data,[formSection('DHCPv6 前缀委派','请求长度只是建议，实际委派结果由运营商决定。',field('请求前缀',control))],undefined,base)));
  }
  if(route.base===base+'/lan'){
    if(!Object.hasOwn(lanModes,lan.mode)&&!lan.reason)return settingsPage(card('局域网地址分配',hint('设备未提供当前配置。')));
    if(lan.reason)return settingsPage(card('局域网地址分配不可编辑',hint(lan.reason)));
    return settingsPage(card(null,form('ipv6_lan',data,[formSection('主局域网','停止分配不会关闭路由器自身的 IPv6。已获得的客户端地址可能保留至有效期结束。',
      field('分配方式',select('mode',lanModes,lan.mode)))],undefined,base)));
  }
  const readings=statusList([['有线 IPv6',''],['默认路由接口',''],['已委派前缀','']]);
  const cells=[...readings.querySelectorAll('dd')];
  const update=live=>{
    const statuses=[live?.wired_up==null?'未知':live.wired_up?'已连接':'未连接',Array.isArray(live?.routes)?live.routes.join('、')||'未发现':'未知',
      Array.isArray(live?.prefixes)?live.prefixes.map(p=>p.prefix+' · '+p.interface).join('\n')||'未收到':'未知'];
    statuses.forEach((text,index)=>{if(cells[index].textContent!==text)cells[index].textContent=text;});
  };
  update(data.live);
  const groups=el('div',{class:'ipv6-groups'},card('当前状态',readings),card('网络设置',
    settingRow('有线前缀请求','#'+base+'/wan','ethernet-port',wan.reason?'只读':requestName(wan.request),'DHCPv6 · 有线 WAN'),
    settingRow('局域网地址分配','#'+base+'/lan','router',lan.reason?'只读':lanModes[lan.mode],'路由通告与 DHCPv6')));
  const screen=settingsPage(groups);screen.updateIpv6=update;return screen;
}
