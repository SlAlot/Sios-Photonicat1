import {clientState} from './display.js';
import {el,button,card,settingsPage,settingRow,statusList,hint,pageMessage} from './ui.js';
import {clientMac} from './client-address.js';

export function clientAccessPage({details,overview,route,apply,configure,reload}) {
  const policy=details?.data, mac=clientMac(route.params.get('device'));
  if(!Array.isArray(policy?.paused)||!policy.revision) return settingsPage(pageMessage('暂时无法读取限制',details?.error||'设备没有返回完整的访问配置。',
    {tone:'error',action:button('重新读取',reload,{icon:'refresh-cw'})}));
  const records=policy.paused;
  if(route.base==='devices/paused') {
    if(!records.length) return settingsPage(pageMessage('没有暂停上网的设备',
      '在设备详情中暂停上网后，该设备会显示在这里。',{tone:'empty'}));
    return settingsPage(card('已暂停的设备',records.map(record=>settingRow(record.name||record.mac,
      '#devices/access?'+new URLSearchParams({device:record.mac,from:'paused'}),'monitor-smartphone','',record.name?record.mac:''))));
  }
  if(!mac) return settingsPage(pageMessage('设备标识无效','请返回设备列表重新选择。',{tone:'error'}));
  const clients=overview?.lan?.devices;
  const matches=Array.isArray(clients)?clients.filter(row=>clientState(row)==='online'&&clientMac(row.mac)===mac):[];
  const record=records.find(item=>item.mac===mac), row=matches.length===1?matches[0]:null;
  const name=row?.name||row?.hostname||record?.name||mac;
  const status=el('p',{class:'form-status',role:'status'});
  const action=button(record?'恢复上网':'暂停上网',()=>apply(action,status,async()=>{
    const payload={mac,paused:!record};
    if(!record && name!==mac) payload.name=Array.from(name.replace(/[\u0000-\u001f\u007f-\u009f]/g,'')).slice(0,64).join('');
    const retained=await configure('client_access',payload,policy.revision,status);
    if(retained && action.isConnected) await reload();
  }),{primary:!!record});
  const unavailable=record?!policy.can_restore:!policy.can_pause||!row||row.stale||overview.lan.stale;
  const identity=card(null,el('div',{class:'client-identity'},el('div',{},el('h2',{},name),name===mac?null:el('p',{},mac))));
  const screen=settingsPage(identity,card('访问策略',statusList([['主网络上网',record?'已设置暂停':'未设置限制']]),
    hint(record?'恢复后将移除此设备的限制。其他防火墙规则继续生效。':'暂停后，设备仍可访问局域网和路由器。'),
    unavailable?hint((record||!policy.can_pause?policy.reason:'')||'需要最新且唯一的客户端记录才能暂停上网。'):
      el('div',{class:'remove-config','data-operation':'network'},action,status)),
    card('生效范围',hint('按此 MAC 地址限制主 LAN 经 WAN 发起的 IPv4 和 IPv6 流量。使用其他 MAC、访客网络或 VPN 出口的连接不在此规则范围内。')));
  screen.classList.add('client-detail','client-access');
  screen.refreshOnReturn=true;
  return screen;
}
