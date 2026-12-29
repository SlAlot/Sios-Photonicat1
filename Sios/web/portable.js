import {batteryRow,powerPage,powerPath} from './battery.js';
let usbPage;
export async function preparePortable(){
  if(feature('swrt') && feature('usb') && supports('hardware_status') && !usbPage){
    try {
      ({usbPage}=await import('./photonicat.js'));
    } catch {
      // Keep other pages usable if the optional host module is missing.
    }
  }
}
import {card,hint,statusList,settingRow,settingsPage} from './ui.js';
import {supports,visible,writable,feature} from './features.js';
import {uptime,managementUrl} from './display.js';

const entries={
  internet:[
    ['蜂窝网络','cellular','cellular'],['信令解析','cellular/signaling','activity'],['有线网络','wired','ethernet-port'],['Wi-Fi 中继','repeater','wifi'],
    ['USB 共享上网','usb/tether','usb'],['USB 对外供网','usb/output','usb'],
    ['LAN 与 DHCP','lan','network'],['端口 VLAN','lan/vlan','ethernet-port'],['IPv6','ipv6','globe'],
    ['DNS','dns','globe'],['工作模式','mode','router'],['网络备份','multiwan','network'],
    ['网络聚合','aggregation','network'],['硬件加速','acceleration','zap'],['队列管理','sqm','activity'],
    ['组播','multicast','network'],['IPTV','iptv','monitor'],['动态 DNS','ddns','globe'],
    ['WireGuard','wireguard','lock'],['防火墙','firewall','shield'],['网络诊断','diagnostics','activity']
  ],
  system:[
    ['关于本机','about','info'],['显示与外观','appearance','sun'],['日期与时间','time','clock'],
    ['管理账号','account','lock'],['新手引导','guide','globe'],['系统更新','update','refresh-cw'],
    ['备份与恢复','backup','download'],['定时重启','reboot','reboot-clock'],['系统日志','logs','terminal'],
    ['设备按键','buttons','settings'],['设备灯光','lights','sun'],['USB 功能','usb','usb'],
    ['通知提醒','notifications','bell'],['Sios-AI 智能助手','agent','sparkles'],['软件商店','software','package'],
    ['插件中心','plugins','layout-grid'],['调试功能','debug','settings']
  ]
};

export function portableView(route,details,snapshot,actions){
  const path=route.base, data=details?.data;
  if(path===powerPath()&&visible(path))return powerPage(details,actions);

  if(feature('swrt')&&path==='system/usb')return usbPage ? usbPage(details,actions) : settingsPage(card('USB 功能',hint('USB 页面组件未加载，请刷新页面。')));
  if(feature('swrt'))return null;
  if(Object.hasOwn(entries,path)){
    const rows=entries[path].filter(([,id])=>!(id.startsWith('usb/')&&visible('system/usb'))&&(id!=='cellular/signaling'||!supports('cellular'))&&visible(path+'/'+id)).map(([name,id,icon])=>settingRow(name,'#'+path+'/'+id,icon));
    if(path==='system'&&visible(powerPath()))rows.splice(1,0,batteryRow(snapshot?.power));
    if(path==='system'&&!feature('no_luci'))rows.push(settingRow('打开 LuCI',managementUrl(location),'external-link','8080'));
    return settingsPage(card(null,...rows));
  }
  if(path==='system/about'&&!feature('integrated')){
    const board=data||snapshot.board||{};
    return settingsPage(card('本机信息',statusList([['设备型号',board.model||'—'],['主机名',board.hostname||'—'],
      ['系统版本',board.release?.description||board.release?.version||'—'],['内核',board.kernel||'—'],['Sios',snapshot.version]])));
  }
  if(path==='system/time'&&!writable('timezone')){
    const local=data?.localtime;
    return settingsPage(card('系统时间',details?.error?hint(details.error):statusList([
      ['设备时间',Number.isFinite(local)?new Date(local*1000).toISOString().slice(0,19).replace('T',' '):'—'],
      ['运行时间',uptime(data?.uptime)]])));
  }
  if(path==='internet/wired'&&!writable('wan')){
    const current=data?.runtime;
    return settingsPage(card('有线网络',details?.error?hint(details.error):statusList([
      ['接口',current?.device||data?.device||'—'],['状态',current?.up==null?'未知':current.up?'已连接':'未连接'],
      ['协议',data?.protocol?.toUpperCase()||'—'],['IPv4',current?.addresses?.map(a=>a.address).join('、')||'—'],
      ['DNS',current?.dns?.join('、')||'—']])));
  }
  return null;
}
