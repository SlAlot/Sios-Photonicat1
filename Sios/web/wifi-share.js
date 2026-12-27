import {actionRow,button,el,hint} from './ui.js';
import {call} from './api.js';

let activeShare;
export function closeWifiShare() {
  activeShare?.(false);
}

// Only request the credential-bearing matrix after an explicit activation.
export function shareWifi(label, selection, detail = '使用已保存的无线设置') {
  return actionRow(label,detail,event=>openCode(event.currentTarget,selection()));
}

function openCode(trigger,{section,revision,security}) {
  closeWifiShare();
  const heading=el('h2',{id:'wifi-share-heading'},'扫码加入 Wi-Fi');
  const status=el('p',{role:'status',class:'wifi-share-status'},'正在生成入网码…');
  const canvas=el('canvas',{role:'img','aria-label':'Wi-Fi 入网二维码',hidden:true});
  const note=hint(security==='owe' ? '如手机扫码后未加入，请在 Wi-Fi 列表选中此网络，无需输入密码。' : '持有码的人可以加入此网络。');
  const dismiss=button('完成',()=>close(),{primary:true});
  const dialog=el('dialog',{class:'wifi-share-dialog','aria-labelledby':heading.id},el('header',{class:'dialog-header'},heading),
    el('div',{class:'dialog-body'},status,canvas,note),el('div',{class:'actions dialog-footer'},dismiss));
  const lifetime=new AbortController();
  function close(restoreFocus=true){
    if(lifetime.signal.aborted)return;
    activeShare=null;
    lifetime.abort();canvas.width=canvas.height=0;dialog.close();dialog.remove();
    if(restoreFocus && trigger.isConnected && !document.hidden)trigger.focus({preventScroll:true});
  }
  activeShare=close;
  dialog.addEventListener('cancel',e=>{e.preventDefault();close();});
  window.addEventListener('hashchange',closeWifiShare,{once:true,signal:lifetime.signal});
  window.addEventListener('pagehide',closeWifiShare,{once:true,signal:lifetime.signal});
  document.addEventListener('visibilitychange',()=>{if(document.hidden)closeWifiShare();},{signal:lifetime.signal});
  document.body.append(dialog);dialog.showModal();dismiss.focus({preventScroll:true});
  void call('wifi_share',{section,revision}).then(result=>{
    if(lifetime.signal.aborted || !trigger.isConnected){if(dialog.isConnected)close();return;}
    const rows=result.rows,size=rows?.length;
    if(!Array.isArray(rows)||size<21||size>177||(size-21)%4||!rows.every(r=>typeof r==='string'&&r.length===size&&/^[01]+$/.test(r)))throw Error('设备返回的二维码无效，请重试。');
    const step=8,margin=4;
    canvas.width=canvas.height=(size+2*margin)*step;
    const ctx=canvas.getContext('2d');
    ctx.fillStyle='#fff';ctx.fillRect(0,0,canvas.width,canvas.height);ctx.fillStyle='#000';
    rows.forEach((row,y)=>{for(let x=0;x<size;x++)if(row[x]==='1')ctx.fillRect((x+margin)*step,(y+margin)*step,step,step);});
    status.textContent=result.ssid;canvas.hidden=false;
  }).catch(error=>{if(!lifetime.signal.aborted){status.textContent=error.message;note.hidden=true;}});
}
