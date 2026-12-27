import {card,field,formSection,hint,select,settingsPage,statusList} from './ui.js';

const enabledLabels={false:'关闭',true:'启用'};
const labels=data=>Object.fromEntries((data.devices||[]).map(x=>[x.id,x.label||x.id]));

function usbOutputPage(data,submit) {
  const isolated=data.activation_ready===true;
  const canEnable=isolated && data.compiled===true && data.available===true;
  const status=statusList([
    ['固件支持',data.compiled?'已为当前机型编译':'当前机型未编译'],
    ['设备模式口',data.available?'硬件就绪':'当前不可用'],
    ['网络隔离与 DHCP',isolated?'已就绪':'尚未完成'],
    ['虚拟网口','siosg0'],
    ['USB 链路',data.link===true?'已连接':data.link===false?'未连接':'状态未知']
  ]);
  const reason=isolated ? '启用此功能需要固件支持，且设备具有可用的 USB 设备模式口。' : '当前固件尚不支持为 USB 对端提供隔离的子网和 DHCP，暂时无法启用对外供网。';
  const overview=card('接入状态',status,canEnable?null:hint(reason));
  if(!canEnable){
    if(!data.configured)return settingsPage(overview);
    const stop=submit('usb_output',data,[hint('停用后，经 USB 连接的设备将断网。')],()=>({enabled:false}));
    stop.querySelector('button[type="submit"]').textContent='停用 USB 供网';
    return settingsPage(overview,card('已有配置',stop));
  }
  const enabled=select('enabled',enabledLabels,String(!!data.configured));
  const controls=formSection('USB 网络输出','启用后，对端可通过此 USB 端口上网。应用时请保留其他管理连接。',field('功能',enabled));
  return settingsPage(overview,card(null,submit('usb_output',data,[controls],()=>({enabled:enabled.value==='true'}))));
}

export function linkPage(kind,data,submit){
  if(kind==='usb_output')return usbOutputPage(data,submit);
  const enabled=select('enabled',enabledLabels,String(!!data.configured));
  const device=select('device',labels(data),data.device||data.devices?.[0]?.id||'');
  const controls=formSection('USB 上联','接入 USB 转 RJ45 网卡，或连接已开启网络共享的手机。关闭功能时不会修改蜂窝模组配置。',field('功能状态',enabled),field('USB 网卡',device));
  const editor=submit(kind,data,[controls],()=>({enabled:enabled.value==='true',device:device.value||data.device}));
  const save=editor.querySelector('button[type="submit"]');
  const refresh=editor.refreshAvailability;
  editor.refreshAvailability=()=>{
    refresh();
    device.disabled=enabled.value!=='true'||!data.devices?.length;
    if(!data.devices?.length&&(!data.configured||enabled.value==='true'))save.disabled=true;
  };
  editor.addEventListener('change',editor.refreshAvailability);
  editor.refreshAvailability();
  return settingsPage(card(null,editor),card('接入状态',statusList([
    ['设备',data.configured?(labels(data)[data.device]||data.device||'已配置'):'未配置'],
    ['连接状态',data.link===true?'已连接':data.link===false?'未连接':'未检测']
  ])),hint('请先连接 USB 网卡，或开启手机的 USB 网络共享。每个设备仅识别有线 USB 网络，不会把内置蜂窝模组当作手机热点。'));
}
