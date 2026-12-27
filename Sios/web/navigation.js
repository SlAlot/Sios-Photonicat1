// HIG Navigation: tabs are stable destinations; task-specific settings are pushed
// inside a tab. A URL represents the same screen after refresh and browser Back.
import {supports,feature} from './features.js';
import {integratedProfile} from './display.js';
import {searchDestination} from './network-search.js';
export const destinations = {
  overview: ['概览', 'home'], internet: ['网络', 'globe'], wifi: ['无线', 'wifi'],
  devices: ['设备', 'monitor-smartphone'], system: ['系统', 'settings']
};
const screens = {
  'overview/network': ['网络拓扑', 'overview'],
  'internet/cellular': ['蜂窝网络', 'internet'],
  'internet/cellular/mobile-network': ['移动网络与APN', 'internet/cellular'],
  'internet/cellular/signaling': ['信令解析', 'internet/cellular'],
  'internet/cellular/modem': ['Modem 刷入', 'internet/cellular'],
  'internet/cellular/quota': ['流量限额', 'internet/cellular'],
  'internet/cellular/dial': ['数据连接', 'internet/cellular'],
  'internet/cellular/signal': ['信号与服务小区', 'internet/cellular'],
  'internet/cellular/locks': ['锁频与锁小区', 'internet/cellular'],
  'internet/cellular/neighbors': ['邻区', 'internet/cellular/signal'],
  'internet/cellular/sms': ['短信', 'internet/cellular'],
  'internet/cellular/at': ['AT 指令', 'internet/cellular'],
  'internet/wired': ['有线网络', 'internet'],
  'internet/repeater': ['Wi-Fi 中继', 'internet'],
  'internet/usb/tether': ['USB 共享上网', 'internet'],
  'internet/usb/output': ['USB 对外供网', 'internet'],
  'internet/mode': ['整机工作模式', 'internet'],
  'internet/mode/setup': ['切换工作模式', 'internet/mode'],
  'internet/wired/setup': ['上网配置', 'internet/wired'],
  'internet/repeater/setup': ['中继设置', 'internet/repeater'],
  'internet/usb/tether/setup': ['USB 共享设置', 'internet/usb/tether'],
  'internet/usb/output/setup': ['USB 输出设置', 'internet/usb/output'],
  'internet/lan': ['LAN 与 DHCP', 'internet'],
  'internet/lan/vlan': ['端口 VLAN', 'internet'],
  'internet/lan/vlan/setup': ['端口 VLAN 设置', 'internet/lan/vlan'],
  'internet/multicast': ['局域网组播', 'internet'],
  'internet/iptv': ['IPTV 专口', 'internet'],
  'internet/iptv/setup': ['电视专口设置', 'internet/iptv'],
  'internet/multicast/setup': ['组播方式', 'internet/multicast'],
  'internet/lan/bindings': ['地址绑定与租约', 'internet'],
  'internet/lan/binding': ['固定地址', 'internet/lan/bindings'],
  'internet/dns': ['DNS', 'internet'],
  'internet/dns/upstream': ['上游解析服务器', 'internet/dns'],
  'internet/dns/local': ['局域网设备名称', 'internet/dns'],
  'internet/dns/local/edit': ['本地名称', 'internet/dns/local'],
  'internet/diagnostics': ['网络诊断', 'internet'],
  'internet/multiwan': ['网络备份', 'internet'],
  'internet/aggregation': ['网络聚合', 'internet'],
  'internet/acceleration/qos': ['智能网络中心', 'internet/acceleration'],
  'internet/acceleration': ['硬件加速', 'internet'],
  'internet/sqm': ['队列管理', 'internet'],
  'internet/sqm/setup': ['整形设置', 'internet/sqm'],
  'internet/ddns': ['动态 DNS', 'internet'],
  'internet/wireguard': ['WireGuard', 'internet'],
  'internet/wireguard/standard': ['标准隧道配置', 'internet/wireguard'],
  'internet/wireguard/setup': ['隧道配置', 'internet/wireguard'],
  'internet/wireguard/import': ['导入 WireGuard 配置', 'internet/wireguard'],
  'internet/ipv6': ['IPv6', 'internet'],
  'internet/ipv6/wan': ['有线前缀请求', 'internet/ipv6'],
  'internet/ipv6/lan': ['局域网地址分配', 'internet/ipv6'],
  'internet/ports': ['网口设置', 'internet/wired'],
  'internet/firewall': ['防火墙', 'internet'],
  'internet/firewall/upnp': ['自动端口映射', 'internet/firewall'],
  'internet/firewall/upnp/setup': ['映射策略', 'internet/firewall/upnp'],
  'internet/firewall/forwarding': ['端口转发', 'internet/firewall'],
  'internet/firewall/input': ['路由器入站规则', 'internet/firewall'],
  'internet/firewall/edit': ['编辑规则', 'internet/firewall'],
  'wifi/scan': ['扫码连接WiFi', 'wifi'],
  'wifi/guest': ['访客网络', 'wifi'],
  'wifi/power': ['主网启停', 'wifi'],
  'wifi/bands': ['多频设置', 'wifi'],
  'wifi/pairing': ['双频合一', 'wifi'],
  'wifi/radios': ['信道与带宽', 'wifi'],
  'wifi/2g': ['2.4 GHz', 'wifi'], 'wifi/5g': ['5 GHz', 'wifi'], 'wifi/6g': ['6 GHz', 'wifi'],
  'wifi/shared': ['双频网络', 'wifi'],
  'devices/dhcp': ['DHCP 租约设置', 'devices'],
  'devices/ports': ['物理网口', 'devices'],
  'devices/client': ['设备详情', 'devices'],
  'devices/platform': ['设备系统', 'devices'],
  'devices/name': ['显示名称', 'devices'],
  'devices/paused': ['访问管理', 'devices'],
  'devices/access': ['互联网访问', 'devices'],
  'system/about': ['关于本机', 'system'],
  'system/account': ['管理账号', 'system'],
  'system/guide': ['新手引导', 'system'],
  'system/time': ['日期与时间', 'system'],
  'system/logs': ['系统日志', 'system'],
  'system/update': ['系统更新', 'system'],
  'system/backup': ['配置备份', 'system'],
  'system/buttons': ['设备按键', 'system'],
  'system/reboot': ['定时重启', 'system'],
  'system/lights': ['设备灯光', 'system'],
  'system/debug': ['调试功能', 'system'],
  'system/notifications': ['通知提醒', 'system'],
  'system/battery': ['电池与供电', 'system'],
  'system/photonicat': ['光影猫管理', 'system'],
  'system/usb': ['USB 功能', 'system'],
  'system/appearance': ['显示与外观', 'system'],
  'system/agent': ['Sios-AI智能助手', 'system'],
  'system/software': ['软件商店', 'system'],
  'system/plugins': ['插件中心', 'system'],
  'system/plugin': ['插件设置', 'system/plugins'],
  'system/plugin-services': ['插件自启动管理', 'system/plugins'],
  'system/advanced': ['高级管理', 'system']
};
const portDestinations = new Set(['internet/ports','internet/multiwan','internet/iptv','internet/iptv/setup']);

export function routeInfo(hash) {
  let id = hash.replace(/^#/, '');
  const [path,query = ''] = id.split('?');
  const params=new URLSearchParams(query);
  const thread = path === 'internet/cellular/sms' ? params.get('thread') : null;
  id = path === 'overview/traffic' ? 'overview' : path === 'internet/cellular/sim' ? 'internet/cellular/signal' : path;
  if (path === 'internet/hnat-qos') id = 'internet/acceleration/qos';
  if (path === 'internet/usb'||(feature('swrt')&&['internet/usb/tether','internet/usb/tether/setup'].includes(path))) id = 'system/usb';
  const wireless = /^wifi\/network\/[A-Za-z0-9_-]{1,64}$/.test(id);
  const radio = /^wifi\/radio\/[A-Za-z0-9_]{1,64}$/.test(id);
  if (!radio && !wireless && !Object.hasOwn(destinations, id) && !Object.hasOwn(screens, id)) id = 'overview';
  let [title, parent] = radio ? ['频段设置','wifi/radios'] : wireless ? ['无线网络', 'wifi']
    : screens[id] || [id === 'overview' ? '网络总览' : destinations[id][0], null];
  const base = id;
  if(base==='internet/cellular/signaling'&&!supports('cellular'))parent='internet';
  const origin = params.get('from') || '';
  if(base==='system/guide'&&params.get('setup')==='1'){id+='?setup=1';parent=null;}
  if(base==='system/plugin'&&/^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/.test(params.get('name')||'')) {
    id+='?'+new URLSearchParams({name:params.get('name')});
  }
  if (base === 'internet/cellular/locks' && ['overview','signal'].includes(origin) && params.get('modem') &&
      params.get('modem').length <= 128 && /^(NR|LTE|NR_NSA)\.\d{1,4}\.\d{1,7}$/.test(params.get('cell'))) {
    id += '?' + new URLSearchParams({from:origin, modem:params.get('modem'), cell:params.get('cell')});
    if(origin==='signal'&&params.get('source')==='serving')id+='&source=serving';
    parent = origin === 'signal' ? 'internet/cellular/signal' : 'overview';
    title = '锁小区';
  } else if(base==='internet/cellular/locks' && origin==='signal' && !params.has('cell')) {
    id+='?from=signal';parent='internet/cellular/signal';title='锁小区';
  }
  if ((wireless || ['wifi/shared','wifi/power','wifi/pairing','wifi/radios'].includes(base)) && ['2g','5g','6g'].includes(origin) && !(base==='wifi/pairing'&&origin==='6g')) {
    parent = 'wifi/' + origin;
    id += '?' + new URLSearchParams({from:origin});
  }
  if (radio && /^wifi\/(?:[256]g|(?:radios|shared|network\/[A-Za-z0-9_-]{1,64})(?:\?from=[256]g)?)$/.test(origin)) {
    parent = origin;
    id += '?' + new URLSearchParams({from:origin});
  }
  if (base==='internet/dns/local/edit') title=params.has('id')?'编辑设备名称':'添加设备名称';
  if(params.get('from')==='search'&&searchDestination(base)){id+='?from=search';parent='internet';}
  if(base==='internet/cellular/neighbors'&&params.get('from')==='signal'){id+='?from=signal';parent='internet/cellular/signal';}
  if(base==='internet/lan/bindings' && params.get('from')==='lan') { id+='?from=lan'; parent='internet/lan'; }
  if(base==='internet/lan'&&origin==='repeater'){
    const address=params.get('address');
    id+='?'+new URLSearchParams({from:origin,...(/^(\d{1,3}\.){3}\d{1,3}$/.test(address)?{address}:{})});
    parent='internet/repeater';
  }
  if(base==='internet/lan/binding' && params.get('from')==='lan') parent='internet/lan/bindings?from=lan';
  if(base==='devices/access')parent=params.get('from')==='paused'?'devices/paused':params.has('device')?'devices/client?'+new URLSearchParams({device:params.get('device')}):'devices';
  if(['devices/platform','devices/name'].includes(base)&&params.has('device'))parent='devices/client?'+new URLSearchParams({device:params.get('device')});
  if(base==='system/backup'&&params.get('from')==='update'){id+='?from=update';parent='system/update';}
  if (origin==='devices' && portDestinations.has(base)) {
    id+='?from=devices';
    parent=base==='internet/iptv/setup'?'internet/iptv?from=devices':'devices/ports';
  }
  if(base==='internet/ports'&&params.get('from')==='network'){id+='?from=network';parent='internet';}
  if(['internet/lan/binding','internet/dns/local/edit'].includes(base)&&params.get('from')==='devices'&&params.get('device'))parent='devices/client?'+new URLSearchParams({device:params.get('device')});
  if(base==='internet/firewall/edit')parent=params.get('kind')==='rule'?'internet/firewall/input':'internet/firewall/forwarding';
  if (thread != null && base === 'internet/cellular/sms') id += '?'+new URLSearchParams({thread});
  if(['internet/lan/binding','internet/dns/local/edit','internet/firewall/edit','devices/client','devices/access','devices/platform','devices/name'].includes(base)){
    const allowed=new URLSearchParams();
    for(const key of ['id','device','kind','from'])if(params.has(key))allowed.set(key,params.get(key));
    if(allowed.size)id+='?'+allowed;
  }
  return { id, base, params, thread, tab: base.split('/')[0], title, parent:thread != null ? base : parent };
}

// Respect the entry context (e.g. a lease opened from a device, or a search result).
export function parentScreens(route) {
  const chain=[];
  for(let parent=route.parent;parent;){
    const screen=routeInfo(parent);
    chain.unshift(screen);
    parent=screen.parent;
  }
  return chain;
}

// Look up the immediate child of the destination, even when a breadcrumb skips a level.
export function returnDestination(previous, destination) {
  if (!previous) return null;
  let child = routeInfo(previous);
  while (child.parent) {
    if (child.parent === destination) return child.id;
    child = routeInfo(child.parent);
  }
  return null;
}

// Settings opened in a device's context keep its sidebar/Dock selection.
export const navTab=route=>route.parent?.startsWith('devices/') ||
  (portDestinations.has(route.base) && route.id.endsWith('?from=devices')) ? 'devices' : route.tab;

export function pageOffset(previous,next) {
  const before=routeInfo(previous),after=routeInfo(next);
  if(before.id===after.id||navTab(before)!==navTab(after))return 0;
  if(parentScreens(after).some(parent=>parent.id===before.id))return 18;
  if(parentScreens(before).some(parent=>parent.id===after.id))return -12;
  return 0;
}
