import {hardwarePage,diskKeepaliveCard} from './hardware.js';
import {button,card,hint,settingsPage,statusList} from './ui.js';
import {supports,writable} from './features.js';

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

function normalize(data){
  const link=data.tether;
  const valid=typeof link?.configured==='boolean'&&link.revision&&Array.isArray(link.devices);
  const mode=valid?(link.configured?'uplink':'storage'):data.usb?.mode;
  return {...data,usb_mode:mode,usb_host:true,usb_output:false,revision:valid?link.revision:null,
    usb_error:!valid&&supports('usb_tether')?'无法读取 USB 上联，请刷新连接状态。':'',
    usb_policy:link?.policy||'backup',usb_uplink_protocol:link?.protocol||'auto',
    usb_devices:valid?link.devices:[],usb_online:link?.link===true,
    usb_device:valid&&link.devices.some(d=>d.id===link.device)};
}

export function usbPage(details,actions){
  if(!details?.data?.usb?.revision)return settingsPage(card('USB 功能',hint(details?.error||'暂时无法读取工作模式。')));
  const data=normalize(details.data);
  const reload=()=>actions.render(true);
  const editable=!!data.revision&&writable('usb_tether')&&supports('usb_tether');
  return hardwarePage('usb',{data},actions.call,{
    uplink:supports('usb_tether')||data.usb_mode==='uplink',editable,reload,
    devices(current){
      const rows=current.devices;
      return [diskCard(current.disk,actions),rows?.length?card('外接 USB 设备',statusList(rows.map(d=>[d.name||'USB 设备 '+d.path,d.speed?d.speed+' Mbps':'速率未知']))):
        !Array.isArray(rows)?card('外接 USB 设备',hint('无法读取 USB 状态。')):null].filter(Boolean);
    },
    async read(){
      const [status,tether]=await Promise.all([actions.call('hardware_status'),supports('usb_tether')?actions.call('usb_tether'):null]);
      return normalize({...status,tether});
    },
    async save(current,fields,note){
      if(!editable||!current.revision)return;
      const enabled=fields.usb_mode==='uplink';
      if(!enabled&&current.usb_mode==='storage'){note.textContent='已使用 USB 主机模式。';return;}
      const payload=enabled?{enabled,policy:fields.usb_policy,protocol:fields.usb_uplink_protocol}:{enabled};
      if(await actions.configure('usb_tether',payload,current.revision,note))await reload();
    }
  });
}
