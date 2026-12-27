import {usbModeCard,usbControls,diskKeepaliveCard} from './hardware.js';
import {button,card,el,field,hint,settingRow,settingsPage,statusList} from './ui.js';
import {supports} from './features.js';

function diskCard(d,{call,apply,confirm,render}){
  if(!d)return null;
  if(!supports('hardware_save')||!d.revision)return card('硬盘保活',statusList([
    ['保活服务',d.running?'运行中':d.enabled?'未运行':'已停用'],['读取间隔',d.interval+' 秒']]));
  const devices=d.devices.map(v=>({...v,model:v.model||'',selectable:true}));
  const result=diskKeepaliveCard({...d,devices,available:true,runtime:[]},async (method,args)=>{
    const reply=await call(method,{...args.disk_keepalive,section:'disk',revision:d.revision,confirm:true,action:'Save'});
    if(!reply?.disk)throw new Error('硬盘状态未确认。');
    return reply;
  },()=>render(true),()=>confirm('保存保活设置','将重新启动保活服务。','确认',true));
  const group=result.querySelector('.group');
  for(const v of devices){
    const status=hint('');
    const test=button('测试读取 '+v.name,()=>apply(test,status,async()=>{
      if(!await confirm('测试读取 '+v.name,'会唤醒这块硬盘并读取 1 MiB。','确认',true))return;
      const reply=await call('hardware_save',{section:'disk',revision:d.revision,confirm:true,action:'Test',id:v.id});
      if(!reply?.ok||!reply.disk)throw new Error('硬盘状态未确认。');
      status.textContent='已完成 1 MiB 直接读取。';
    }));
    group.append(test,status);
  }
  return result;
}

export function usbPage(details,actions){
  const {render}=actions;
  const {devices,usb,disk}=details?.data||{};
  const state=usb?.mode;
  const {mode,known}=usbControls(state,null,supports('usb_tether'),false,false);
  const storage=el('div',{},state==='storage'?diskCard(disk,actions):null);
  const notice=el('p',{class:'hint',role:'status','aria-live':'polite'});
  const configure=settingRow('USB 上联设置','#internet/usb/tether','usb-connector','','通过手机共享网络或外接 USB 网卡接入互联网');
  const sync=()=>{
    storage.hidden=state!=='storage'||mode.value!=='storage';
    configure.hidden=!supports('usb_tether')||(state!=='uplink'&&mode.value!=='uplink');
    notice.textContent=state==='uplink'?'停用 USB 上联后将恢复主机模式。':
      mode.value==='uplink'?'请在 USB 上联设置中启用连接。':'USB 主机已就绪，可接入 U 盘、硬盘等外设。';
  };
  mode.disabled=!supports('hardware_save')||!usb?.revision||!known;
  mode.addEventListener('change',sync);sync();
  const main=usbModeCard(field('工作模式',mode),configure,notice,button('刷新连接状态',()=>render(true)));
  main.querySelector('form').addEventListener('submit',event=>event.preventDefault());
  return settingsPage(usb?.revision?main:card('USB 功能',hint(details?.error||'暂时无法读取工作模式。')),
    storage,devices?.length?card('外接 USB 设备',statusList(devices.map(d=>[d.name||'USB 设备 '+d.path,d.speed?d.speed+' Mbps':'速率未知']))):
    !Array.isArray(devices)?card('外接 USB 设备',hint('无法读取 USB 状态。')):null);
}
