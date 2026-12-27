import {clientState} from './display.js';
import {ipv4Number,subnet} from './network-fields.js';

const macPattern=/^(?:[\da-f]{2}:){5}[\da-f]{2}$/i;
export function clientMac(value){
  const mac=String(value||'').trim().toLowerCase();
  return macPattern.test(mac)&&!(parseInt(mac.slice(0,2),16)&1)&&mac!=='00:00:00:00:00:00'?mac:'';
}
export const observedIp=row=>row.ip||row.ipv4||row.ipAddress||'';
export const observedIps=row=>[...new Set([observedIp(row),...(Array.isArray(row.ips)?row.ips:[])].filter(ip=>ipv4Number(ip)!==null))];
export function leaseRemaining(value,now=Date.now()){
  if(value==null||!/^\d+$/.test(String(value)))return '';
  if(Number(value)===0)return '永久租约';
  const seconds=Math.ceil((Number(value)*1000-now)/1000);
  if(seconds<=0)return '已到期';
  if(seconds<60)return '不足 1 分钟';
  const minutes=Math.floor(seconds/60);
  if(minutes<60)return minutes+' 分钟';
  const hours=Math.floor(minutes/60);
  if(hours<24)return hours+' 小时'+(minutes%60?' '+minutes%60+' 分钟':'');
  return Math.floor(hours/24)+' 天'+(hours%24?' '+hours%24+' 小时':'');
}
export function nameTarget(lan,device,gateway,netmask){
  const mac=clientMac(device),rows=Array.isArray(lan?.devices)?lan.devices:[];
  const matches=rows.filter(row=>mac && clientMac(row.mac)===mac);
  if(matches.length!==1 || lan.stale || matches[0].stale || clientState(matches[0])!=='online')
    return {reason:'需要这台设备当前的在线地址。'};
  const row=matches[0],address=observedIp(row),n=ipv4Number(address);
  if(n===null)return {reason:'设备尚未上报 IPv4 地址。'};
  if(rows.filter(other=>observedIps(other).includes(address)).length!==1)return {reason:'多个设备上报了同一地址，请核对地址分配。'};
  try{
    const network=subnet(gateway,netmask);
    if(n<=network.network||n>=network.broadcast||n===network.address)return {reason:'仅支持主 LAN 的设备地址。'};
  }catch{return {reason:'暂时无法核对主 LAN 地址。'};}
  return {mac,address,label:row.name||row.hostname||mac};
}
export const deviceKey=row=>clientMac(row.mac)||String(row.mac||observedIp(row)||row.name||row.hostname||'');
export const bindingMacs=row=>[row.mac].flat().flatMap(v=>String(v||'').split(/\s+/)).filter(Boolean);
export function addressRecords(data,device){
  const mac=clientMac(device),bindings=Array.isArray(data?.bindings)?data.bindings.filter(r=>mac&&bindingMacs(r).some(v=>clientMac(v)===mac)):null;
  const leases=(data?.leases||[]).filter(r=>mac&&clientMac(r.mac)===mac);
  return {bindings,leases,leaseComplete:data?.leases_available===true&&Array.isArray(data.leases)};
}
