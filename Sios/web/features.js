// Features apply to one authenticated session. A stale build cannot add a method.
const staged = globalThis.document?.querySelector('meta[name="sios-methods"]')?.content.split(' ');
let methods, flags, bands, kinds;
export function resetFeatures(){
  methods=new Set(['overview','capabilities','logout']);
  flags=new Set(); bands=new Set(); kinds=new Set();
}
resetFeatures();
export function setFeatures(profile){
  if(profile?.api!==1 || !Array.isArray(profile.methods) || !profile.methods.includes('overview'))
    throw new Error('设备未返回兼容的 Sios 接口清单。');
  const names=list=>new Set(Array.isArray(list)?list.filter(item=>typeof item==='string'):[]);
  methods=names(profile.methods.filter(m=>!staged || staged.includes(m)));
  flags=names(profile.features); bands=names(profile.bands); kinds=names(profile.kinds);
}
export const supports=name=>methods.has(name);
export const feature=name=>flags.has(name);
export const writable=kind=>supports('config_submit') && supports('config_status') && kinds.has(kind);
const network={
  cellular:'cellular',wired:'wired',repeater:'repeater',mode:'network_mode',lan:'lan',
  multicast:'multicast',iptv:'iptv',dns:'dns',diagnostics:'diagnostics',multiwan:'multiwan',
  aggregation:'aggregation',acceleration:'flow_acceleration',sqm:'sqm',ddns:'ddns',
  wireguard:'wireguard',ipv6:'ipv6',ports:'wired',firewall:'firewall',
};
const system={account:'admin_info',time:'system_time',logs:'system_log',update:'ota_status',
  backup:'backup_info',guide:'setup_status',reboot:'reboot_schedule',debug:'wifi_radios',
  notifications:'notifications_status',agent:'agent_status',software:'packages_list',plugins:'plugins_list',
  plugin:'plugins_list','plugin-services':'plugin_service'};
const specials={
  'internet/lan/vlan':'lan_vlan','internet/acceleration/qos':'hnat_qos','internet/firewall/upnp':'upnp',
  'internet/usb/tether':'usb_tether','internet/usb/output':'usb_output',
  'internet/cellular/sms':'sms_list','internet/cellular/locks':'panel_read',
  'internet/cellular/quota':'cellular_quota_save',
  'internet/cellular/mobile-network':'mobile_network_status','internet/cellular/modem':'modem_flash_status',
  'internet/cellular/dial':'modem_action','wifi/guest':'guest','wifi/radios':'wifi_radios',
  'wifi/radio':'wifi_radios','wifi/power':'wifi_power','wifi/scan':'wifi_share',
  'devices/ports':'wired','devices/access':'client_access','devices/paused':'client_access','devices/dhcp':'lan',
  'devices/name':'client_alias_set','devices/platform':'client_platform_set',
};
export function visible(path){
  const [tab,part,sub]=path.replace(/^#/,'').split('?')[0].split('/');
  const key=[tab,part,sub].filter(Boolean).join('/');
  if(tab==='overview')return !part || feature('topology');
  if(key==='system/battery')return supports('hardware_status')&&feature('battery')&&!feature('photonicat');
  if(key==='system/photonicat')return supports('hardware_status')&&feature('photonicat');
  if(feature('swrt') && tab==='system' && ['lights','buttons'].includes(part))return false;
  if(key==='system/guide')return supports('setup_status')&&supports('setup_progress');
  if(key==='system/agent')return supports('agent_status')&&supports('agent_action');
  if(tab==='system' && ['usb','buttons','lights'].includes(part))return supports('hardware_status')&&feature(part);
  if(tab==='system')return !part || ['about','appearance','advanced'].includes(part) || supports(system[part]);
  if(tab==='wifi'&&!supports('wireless'))return false;
  if(tab==='devices'&&!feature('clients'))return false;
  if(key==='internet/cellular/signaling')return supports('signaling_status');
  if(tab==='internet'&&part==='cellular'&&!supports('cellular'))return false;
  if(key==='internet/cellular/at')return supports('panel_read')&&supports('panel_control');
  const method=specials[key]||specials[tab+'/'+part];
  if(method)return supports(method);
  if(tab==='internet')return part?supports(network[part]):[...Object.values(network),'usb_tether','usb_output','signaling_status'].some(supports);
  if(tab==='wifi'){
    if(['2g','5g','6g'].includes(part))return bands.has(part);
    if(['bands','pairing','shared'].includes(part))return writable('wifi')&&bands.size>1;
  }
  return true;
}
