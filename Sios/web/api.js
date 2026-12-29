export class RpcError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

const guest = '00000000000000000000000000000000';
let session = sessionStorage.getItem('sios-rpc-session') || '';
let requestId = 0;
let sessionExpired;
let accessCheck;
// Share only outstanding, identical dashboard requests within one session.
// Never reuse completed data or share cancellation across navigation scopes.
const pendingReads=new Map();
const sharedMethods=new Set(['overview','hnat_qos','flow_acceleration','hardware_status','multiwan','aggregation']);
function request(method,args,owner,signal){
  if(!sharedMethods.has(method)){
    pendingReads.clear();
    return rpc('sios',method,args,owner,signal).finally(()=>pendingReads.clear());
  }
  if(!args || Object.keys(args).length || signal?.aborted || typeof structuredClone!=='function')
    return rpc('sios',method,args,owner,signal);
  const previous=pendingReads.get(method);
  if(previous && previous.owner===owner && previous.signal===signal)
    return previous.result.then(value=>structuredClone(value));
  const entry={owner,signal};
  entry.result=rpc('sios',method,args,owner,signal).finally(()=>{
    if(pendingReads.get(method)===entry)pendingReads.delete(method);
  });
  pendingReads.set(method,entry);
  return entry.result;
}
const conflictMessage = '局域网内有设备使用相同的网关地址。请先断开两台路由器之间的网线，单独修改其中一台的 LAN 地址。';
let conflict = false;
function setConflict(value) {
  if (value === conflict) return;
  conflict = value;
  window.dispatchEvent(new CustomEvent('sios-lan-conflict', {detail:value}));
}
const expiredMessage = '登录已过期，请重新登录。';
const deniedMessage = '当前账号没有执行此操作的权限。';

async function rpc(object, method, args = {}, owner = session, signal) {
  const controller = new AbortController();
  let timedOut=false,rejectInterrupted;
  const interrupted=new Promise((_,reject)=>{rejectInterrupted=reject;});
  const onAbort=()=>rejectInterrupted(signal?.aborted
    ?signal.reason || new DOMException('Aborted','AbortError')
    :timedOut ? new RpcError('offline','设备响应超时，请稍后重试。')
      : controller.signal.reason || new DOMException('Aborted','AbortError'));
  controller.signal.addEventListener('abort',onAbort,{once:true});
  const abort = () => controller.abort(signal?.reason);
  const timer = setTimeout(()=>{timedOut=true;controller.abort();},['sms_send','hardware_save','mobile_network_save','ota'].includes(method) ? 30000 : 13000);
  if (signal?.aborted) abort();
  else signal?.addEventListener('abort', abort, {once:true});
  let response;
  try {
    const request=(async()=>{
      const reply = await fetch('/ubus', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        cache: 'no-store',
        body: JSON.stringify({ jsonrpc: '2.0', id: ++requestId, method: 'call', params: [owner, object, method, args] }),
        signal: controller.signal
      });
      if (owner === session || owner === guest)
        setConflict(reply.headers?.get('X-Sios-LAN-Conflict') === '1');
      if (reply.status === 401) throw new RpcError('session', expiredMessage);
      if (reply.status === 403) throw new RpcError('denied', deniedMessage);
      if (!reply.ok) throw new RpcError('rpc', '设备未返回可用响应。');
      return reply.json().catch(error => { if (controller.signal.aborted) throw error; return null; });
    })();
    response=await Promise.race([request,interrupted]);
  } catch (error) {
    if (signal?.aborted || error instanceof RpcError) throw error;
    throw new RpcError('offline', '暂时无法连接设备，请核对网络连接。');
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', abort);
    controller.signal.removeEventListener('abort',onAbort);
  }
  const [status, value] = Array.isArray(response?.result) ? response.result : [];
  const errorCode=response?.error?.code;
  if (errorCode === -32004) {
    setConflict(true);
    throw new RpcError('conflict', conflictMessage);
  }
  if(errorCode===-32001)throw new RpcError('session',expiredMessage);
  if(errorCode===-32002)throw new RpcError('denied',deniedMessage);
  if (status !== 0) {
    const loginFailed = object === 'session' && method === 'login';
    throw new RpcError(loginFailed ? 'login' : status === 6 ? 'denied' : 'rpc',
      loginFailed ? '账号或密码错误。' : status === 6 ? deniedMessage : '设备接口暂时不可用。');
  }
  return value;
}

export function hasSession() { return Boolean(session); }

export function onSessionExpired(handler) { sessionExpired = handler; }

export function clearSession() {
  pendingReads.clear();
  resetFeatures();
  session = '';
  accessCheck = null;
  sessionStorage.removeItem('sios-rpc-session');
}

export async function login(username, password) {
  const reply = await rpc('session', 'login', { username, password, timeout: 900 }, guest);
  if (!/^[a-f0-9]{32}$/.test(reply?.ubus_rpc_session || ''))
    throw new RpcError('login', '设备未建立管理会话。');
  pendingReads.clear();
  session = reply.ubus_rpc_session;
  sessionStorage.setItem('sios-rpc-session', session);
}

export async function logout() {
  const owner = session;
  try { if (owner) await rpc('sios', 'logout', {}, owner); }
  finally { if (session === owner) clearSession(); }
}

// uhttpd also reports an access failure if rpcd cannot answer in time.
// Check the session with rpcd. Retrying a write could apply it twice.
function checkSession(owner) {
  if (accessCheck?.owner === owner) return accessCheck.result;
  const check = {owner};
  check.result = (async () => {
    for (const delay of [0, 400, 1200]) {
      if (delay) await new Promise(resolve => setTimeout(resolve, delay));
      if (session !== owner) throw new DOMException('Session changed', 'AbortError');
      try {
        const result = await rpc('session', 'access', {
          scope: 'ubus', object: 'sios', function: 'overview'
        }, owner);
        // An explicit access:false is still an answer from a live session.
        if (typeof result?.access !== 'boolean')
          throw new RpcError('rpc', '暂时无法确认登录状态，请稍后重试。');
        return true;
      } catch (error) {
        if (!['session', 'denied'].includes(error.code)) throw error;
      }
    }
    return false;
  })().finally(() => { if (accessCheck === check) accessCheck = null; });
  accessCheck = check;
  return check.result;
}

async function verifyFailure(error, owner, signal) {
  if (signal?.aborted || !['session', 'denied'].includes(error.code)) throw error;
  const valid = await checkSession(owner);
  if (owner !== session || signal?.aborted) throw new DOMException('Session changed', 'AbortError');
  if (!valid && conflict) throw new RpcError('conflict', conflictMessage);
  if (valid) {
    if (error.code === 'denied') throw error;
    throw new RpcError('rpc', '操作未获确认，请刷新状态后重试。');
  }
  clearSession();
  sessionExpired?.(expiredMessage);
  throw new RpcError('session', expiredMessage);
}

import {supports,resetFeatures,writable,feature} from './features.js';
export {supports};

export async function call(method, args = {}, signal) {
  const owner = session;
  if (!owner) throw new RpcError('session', expiredMessage);
  if (!supports(method)) throw new RpcError('unsupported','此设备尚未接入该功能。');
  let response;
  try {
    if(method==='config_submit'&&!writable(args.kind))throw new RpcError('unsupported','未启用这项配置。');
    if(method==='hardware_save')args={section:args.section,payload:JSON.stringify(args)};
    response=await request(method,args,owner,signal);
  } catch (error) {
    if (signal?.aborted) throw error;
    if (owner !== session) throw new DOMException('Session changed','AbortError');
    return verifyFailure(error, owner, signal);
  }
  if (owner !== session) throw new DOMException('Session changed', 'AbortError');
  if (!response?.ok) {
    const error = new RpcError(response?.error?.code || 'rpc', response?.error?.message || response?.message || '操作未完成。');
    return verifyFailure(error, owner, signal);
  }
  if((method==='config_submit'||method==='config_status')&&response.data?.state==='confirmed')
    return {...response.data,state:'applied'};
  return response.data;
}

async function uploadImage(path, file, signal) {
  const owner = session;
  if (!owner) throw new RpcError('session', expiredMessage);
  let response;
  try {
    response = await fetch(path, {
      method: 'POST',
      headers: {'Content-Type': 'application/octet-stream', Authorization: 'Bearer '+owner},
      body: file,
      signal
    });
  } catch (error) {
    if (signal?.aborted) throw error;
    throw new RpcError('offline', '上传连接已断开，请重新上传。');
  }
  if (owner !== session) throw new DOMException('Session changed', 'AbortError');
  const result = await response.json().catch(() => null);
  if (!response.ok || !result?.ok) {
    const error = new RpcError(result?.error?.code || (response.status === 401 ? 'session' : 'rpc'),
      result?.error?.message || '设备未完成上传和校验。');
    return verifyFailure(error, owner, signal);
  }
  return result.data;
}

export function uploadFirmware(file, signal) {
  if (!feature('firmware_upload')) throw new RpcError('unsupported','设备未提供此服务。');
  return uploadImage('/cgi-bin/sios-firmware-upload', file, signal);
}

export async function uploadModem(modem, dsp, signal) {
  if (!feature('modem_upload')) throw new RpcError('unsupported','设备未提供此服务。');
  if (conflict) {
    await call('modem_flash_status');
    if (conflict) throw new RpcError('conflict', conflictMessage);
  }
  const path = '/cgi-bin/sios-modem-upload?modem_bytes='+modem.size+'&dsp_bytes='+dsp.size;
  return uploadImage(path, new Blob([modem,dsp]), signal);
}

export function uploadSoftwarePackage(file, unsigned, signal) {
  if (!feature('package_upload')) throw new RpcError('unsupported','设备未提供此服务。');
  return uploadImage('/cgi-bin/sios-package-upload'+(unsigned?'?unsigned=1':''), file, signal);
}

export async function openPluginSession() {
  if (!feature('plugin_view')) throw new RpcError('unsupported','设备未提供此服务。');
  const owner=session;
  if(!owner)throw new RpcError('session',expiredMessage);
  let response;
  try {
    response=await fetch('/cgi-bin/sios-plugin-view',{
      method:'POST',headers:{Authorization:'Bearer '+owner},cache:'no-store'
    });
  } catch {
    throw new RpcError('offline','暂时无法连接插件管理接口。');
  }
  if(owner!==session)throw new DOMException('Session changed','AbortError');
  if(!response.ok){
    await call('plugins_list');
    throw new RpcError('denied','暂时无法打开插件设置。');
  }
}

export async function signalingExport(type,generation){
  const owner=session;
  if(!owner||!supports('signaling_packets')||!feature('signaling_export')||!['raw','history'].includes(type))
    throw new RpcError('unsupported','未启用信令导出。');
  const response=await fetch('/cgi-bin/sios-signaling-export?'+new URLSearchParams({type,generation}),{
    headers:{Authorization:'Bearer '+owner},cache:'no-store',redirect:'error'
  });
  if(!response.ok)throw new RpcError('unavailable','无法下载记录，请检查权限与记录状态。');
  const result=await response.blob();
  if(owner!==session)throw new DOMException('Session changed','AbortError');
  return result;
}
