import {el,card,settingRow,settingsPage,field,formSection,hint,statusList} from './ui.js';
import {nameTarget} from './client-address.js';

const directory='internet/dns/local';
export function dnsPage(data,route,{form,remove,input,getSnapshot}) {
  const local=data.local||{},records=local.records||[];
  if(route.base==='internet/dns')return settingsPage(card('域名解析',
    settingRow('上游解析服务器','#internet/dns/upstream','dns-resolver',data.supported?(data.mode==='manual'?'手动':'自动'):'不可编辑'),
    settingRow('局域网设备名称','#'+directory,'network',local.supported?'.'+local.zone:'不可编辑','用名称访问 NAS、打印机等内网设备')));
  if(!local.supported)return settingsPage(card('本地名称不可编辑',hint(local.reason||data.reason||'当前设备未提供本地名称管理。')));
  const itemName=row=>Array.isArray(row.name)?row.name.join('、'):row.name||'未命名';
  if(route.base===directory){
    const managed=records.filter(row=>row.managed);
    const foreign=records.filter(row=>!row.managed);
    return settingsPage(card('本地名称',
      ...managed.map(row=>settingRow(itemName(row),'#'+directory+'/edit?'+new URLSearchParams({id:row.id}),'network','',row.ip)),
      settingRow('添加设备名称','#'+directory+'/edit','square-pen','',managed.length?'':'例如 nas.'+local.zone)),
      foreign.length?card('其他配置提供 · 只读',statusList(foreign.map(row=>[itemName(row),row.ip||'地址未知']))):null);
  }
  const id=route.params.get('id');
  const record=records.find(row=>row.id===id&&row.managed);
  const fromClient=route.parent?.startsWith('devices/client?');
  const device=route.params.get('device');
  const target=fromClient?nameTarget(getSnapshot()?.lan,device,local.gateway,local.netmask):null;
  if(fromClient && (target.reason || (id!==null && record?.ip!==target.address)))return settingsPage(card('请核对设备地址',hint(target.reason||'该记录已不属于此地址。'),settingRow('返回设备详情','#'+route.parent,'network')));
  if(id!==null&&!record)return settingsPage(card('记录已变化',hint('请返回列表核对可编辑的名称。'),settingRow('返回局域网设备名称','#'+directory,'network')));
  const name=input('name',record?.name.split('.')[0],{required:true,maxlength:63,placeholder:'输入名称，例如 nas',autocomplete:'off',autocorrect:'off','aria-describedby':'dns-record-name',pattern:'[A-Za-z0-9]([A-Za-z0-9\\-]{0,61}[A-Za-z0-9])?'});
  const preview=el('output',{class:'dns-record-name',id:'dns-record-name'});
  const showName=()=>{const label=name.value.trim().toLowerCase();preview.textContent=label?label+'.'+local.zone:'本地域名后缀：.'+local.zone;};
  const source=fromClient?el('div',{class:'dns-target'},el('small',{},'当前设备'),el('strong',{},target.label),el('span',{},target.address)):
    field('IPv4 地址',input('ip',record?.ip,{required:true,inputmode:'decimal',placeholder:'设备的 LAN 地址'}));
  const dest=fromClient?route.parent:directory;
  const editor=form('local_dns',{id:fromClient?'client:'+target.mac+':'+target.address+':'+(id||'new'):id||'new',revision:data.revision},
    [formSection(fromClient?'局域网名称':'设备地址',fromClient?null:'使用路由器 DNS 的设备可以通过完整名称访问这个 IPv4 地址。',
      fromClient?source:null,field('设备名称',name),preview,fromClient?hint('名称与 IPv4 地址绑定。地址变化后，名称不会自动更新。'):source)],()=>({id:id||'',...(fromClient?{ip:target.address,device:target.mac}:{})}),dest);
  name.addEventListener('input',showName);editor.addEventListener('draftchange',showName);showName();
  return settingsPage(card(null,editor),record?card('移除名称',remove('local_dns',record,data,dest,fromClient?{ip:target.address,device:target.mac}:{})):null);
}
