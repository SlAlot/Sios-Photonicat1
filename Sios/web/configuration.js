import {button,link} from './ui.js';
import {call} from './api.js';

import {operationNotice,processingSettings} from './operation-notice.js';

const feedback={
  applying:['pending',processingSettings],
  applied:['success','设置成功'],
  saved:['success','设置已保存'],
  unverified:['warning','已保存，生效待确认'],
  partial:['warning','部分设置未生效'],
  failed:['error','设置失败'],
  unknown:['warning','设置结果尚未确认'],
};
const pending=state=>state==='applying';
const written=state=>['applied','saved'].includes(state);
const uncertain=code=>['offline','rpc','session','unavailable'].includes(code);
const taskId=()=>Array.from(crypto.getRandomValues(new Uint8Array(16)),byte=>byte.toString(16).padStart(2,'0')).join('');

export function configuration({fail}) {
  const notice=operationNotice();
  let task=null,timer=0,working=false,disposed=false,settle=null,until=0;

  function paint(next) {
    if(disposed)return;
    const recovering=!task;
    task=next;
    if(pending(next.state)&&Number.isFinite(next.remaining_seconds))
      until=Date.now()+(next.remaining_seconds+8)*1000;
    if(!pending(next.state)){settle?.(written(next.state));settle=null;}
    if(next.state==='idle'){notice.clear();return;}
    // A new session restores unfinished work and recovery links, not old successes.
    const conflict=next.repeater?.phase==='subnet_conflict';
    const address=next.management_address;
    const actionable=conflict||address||next.ap_recovery;
    if(recovering&&!pending(next.state)&&!actionable)return;
    const [kind,label]=feedback[next.state]||feedback.unknown;
    const actions=[];
    if(conflict){
      const params=new URLSearchParams({from:'repeater'});
      if(next.repeater.conflict_interface==='sios_guest')actions.push(link('打开访客网络','#wifi/guest'));
      else if(next.repeater.conflict_interface==='lan'){
        if(typeof next.repeater.suggested_address==='string')params.set('address',next.repeater.suggested_address);
        actions.push(link('打开 LAN 与 DHCP','#internet/lan?'+params));
      }
    }
    if(address&&/^http:\/\/(\d{1,3}\.){3}\d{1,3}\/sios\/$/.test(address)){
      const destination=link('打开新管理地址',address);
      destination.rel='noopener';
      actions.push(destination);
    }
    if(next.state==='unknown')actions.push(button('查询结果',()=>void refresh()));
    if(actions.length||next.ap_recovery)actions.push(button('关闭',notice.clear));
    const waitForRadio = next.state === 'applying' && /DFS|自动选择信道|无线电|无线接口|接入点|热点尚未就绪/.test(next.message || '');
    const detail=[kind==='error'||kind==='warning'||conflict||waitForRadio?next.message:null,next.ap_recovery].filter(Boolean).join(' ');
    notice.show(conflict?'warning':kind,conflict?'中继网段冲突':label,{detail,actions,key:next.id});
  }
  function schedule(){
    clearTimeout(timer);
    if(!disposed&&!document.hidden&&pending(task?.state))timer=setTimeout(()=>void refresh(),2000);
  }
  async function refresh(){
    if(disposed||working)return;
    working=true;
    try{
      const next=await call('config_status',task?.id?{id:task.id}:{});
      if(!until&&pending(next.state))until=Date.now()+55000;
      paint(next);
    }catch(error){
      if(disposed)return;
      if(task?.id){
        const reason=error.code==='not_found'?'尚未找到原任务；不会重新提交。':'暂时无法核对原任务；不会重新提交。';
        // A failed read does not grant another copy of the last server deadline.
        paint({...task,remaining_seconds:null,state:Date.now()<until?'applying':'unknown',message:reason});
      }
      if(error.code!=='busy'&&error.code!=='not_found')fail(error);
    }finally{working=false;schedule();}
  }
  async function run(kind,payload,revision,status,{joinApproved,onAccepted,onStart}={}){
    if(disposed)return false;
    if(working||pending(task?.state))return false;
    if(joinApproved&&!joinApproved())return false;
    const id=taskId();
    onStart?.(id);
    const done=new Promise(resolve=>{settle=confirmed=>resolve(confirmed || (kind==='wifi' && task?.state==='unverified'));});
    const wirelessRestart = kind === 'wifi_radio' || kind === 'wifi' &&
      (payload.radio || payload.band_group || Object.hasOwn(payload,'mlo_enabled'));
    status.textContent='';
    until=Date.now()+(kind==='settings_restore'?205000:wirelessRestart?700000:55000);
    working=true;
    paint({id,state:'applying',message:'正在校验并应用配置…'});
    try{
      const next=await call('config_submit',{id,kind,payload:JSON.stringify(payload),revision});
      if(!['failed','partial'].includes(next.state))onAccepted?.();
      paint(next);
    }
    catch(error){
      if(disposed)return false;
      if(!uncertain(error.code)){paint({id,state:'failed',message:error.message});throw error;}
      onAccepted?.();
      paint({id,state:'applying',message:'响应未收到，正在查询原任务；不会重复提交。'});
      fail(error);
    }finally{working=false;schedule();}
    return done;
  }
  const resume=()=>{if(document.hidden)clearTimeout(timer);else if(pending(task?.state))void refresh();};
  document.addEventListener('visibilitychange',resume);
  return {run,recover:refresh,dispose(){disposed=true;clearTimeout(timer);notice.clear();settle?.(false);document.removeEventListener('visibilitychange',resume);}};
}
