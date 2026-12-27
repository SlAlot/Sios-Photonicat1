// Providers return display-ready records. Never infer a protocol from raw bytes.
import {button,card,el,field,hint,select,settingsPage,statusList} from './ui.js';
import {feature,supports} from './features.js';
import {signalingExport} from './api.js';

function download(blob,name){
  const url=URL.createObjectURL(blob);
  const a=el('a',{href:url,download:name});
  a.click();
  setTimeout(()=>URL.revokeObjectURL(url),30000);
}

export function signalingPage({call,confirm}){
  const state=el('div',{'aria-live':'polite'}), notice=hint(''), list=el('div');
  const filter=select('filter',{standard:'标准',slim:'轻量',ps_only:'协议栈'},'standard');
  const duration=select('duration',{30:'30 秒',60:'1 分钟',120:'2 分钟',300:'5 分钟',0:'持续记录'},'60');
  const actions=el('div',{class:'actions'}), tools=el('div',{class:'actions'});
  let current=null, page=[], offset=0, more=false, busy=false, replay=null;
  const buttons=[];
  function add(group,title,run,disabled=()=>false,options={}){
    const control=button(title,async()=>{
      if(busy||disabled())return;
      busy=true;notice.textContent='';sync();
      try {await run();}
      catch(error){notice.textContent=error.message||'操作失败。';}
      finally{busy=false;sync();}
    },options);
    buttons.push([control,disabled]);group.append(control);
  }
  function sync(){
    for(const [control,disabled] of buttons)control.disabled=busy||disabled();
    duration.disabled=filter.disabled=busy||!!current?.active||!!replay;
  }
  function render(rows,start,hasMore){
    if(!Array.isArray(rows)||rows.length>200||rows.some(r=>!r||typeof r!=='object'||Array.isArray(r)))
      throw new Error('记录格式无效。');
    page=rows;offset=start;more=hasMore&&rows.length>0;
    list.replaceChildren(hint(rows.length?'第 '+(offset+1)+'–'+(offset+rows.length)+' 条':'暂无记录'));
    for(const row of rows){
      const title=[row.time,row.direction,row.protocol,row.summary].filter(v=>typeof v==='string').join(' · ');
      list.append(el('details',{},el('summary',{},title||'查看记录'),el('pre',{},JSON.stringify(row.details??row,null,2))));
    }
  }
  async function read(start){
    if(replay)return render(replay.slice(start,start+50),start,start+50<replay.length);
    const generation=String(current?.generation??'');
    let data;
    try{data=await call('signaling_packets',{offset:String(start),limit:'50',generation});}
    catch(error){if(error.code!=='conflict')throw error;}
    if(!data||(generation&&String(data.generation)!==generation)){
      current=null;render([],0,false);state.replaceChildren(hint('记录已更新，请刷新后重试。'));return;
    }
    render(data?.packets,start,data?.more===true);
  }
  async function refresh(){
    replay=null;current=null;render([],0,false);state.replaceChildren(hint('正在读取设备状态…'));
    try{
      const result=await call('signaling_status');
      if(typeof result?.active!=='boolean')throw new Error('设备未返回采集状态。');
      current=result;
      state.replaceChildren(statusList([['采集状态',current.active?'正在记录':'已停止'],['记录数',current.count??'—']]));
    }catch(e){state.replaceChildren(hint('暂时无法读取采集状态。'));throw e;}
    if(supports('signaling_packets'))await read(0);
  }
  const offline=()=>!current||!!replay;
  add(actions,'刷新状态',refresh);
  if(supports('signaling_start'))add(actions,'开始记录',async()=>{
    if(!await confirm('开始记录信令','记录可能含个人信息，请确认已获授权。','开始记录',false,screen))return;
    await call('signaling_start',{filter:filter.value,duration:duration.value});await refresh();
  },()=>offline()||current.active,{primary:true});
  if(supports('signaling_stop'))add(actions,'停止记录',async()=>{
    await call('signaling_stop');await refresh();
  },()=>offline()||!current.active);
  if(supports('signaling_renegotiate'))add(actions,'重新协商',async()=>{
    if(await confirm('重新协商','可能短暂影响设备连接。','继续',true,screen)){
      await call('signaling_renegotiate');await refresh();
    }
  },offline);
  if(supports('signaling_clear'))add(actions,'清空记录',async()=>{
    if(await confirm('清空记录','设备上的信令记录将被删除，无法撤销。','清空',true,screen)){
      await call('signaling_clear');await refresh();
    }
  },()=>offline()||current.active,{danger:true});
  add(tools,'上一页',()=>read(Math.max(0,offset-50)),()=>offset===0);
  add(tools,'下一页',()=>read(offset+page.length),()=>!more);
  add(tools,'导出本页',()=>download(new Blob([JSON.stringify({packets:page})],{type:'application/json'}),'sios-records.json'),()=>!page.length);
  if(feature('signaling_export')&&supports('signaling_packets')){
    for(const [type,label,name] of [['history','导出历史记录','history.json'],['raw','下载原始日志','signaling.bin']])
      add(tools,label,async()=>download(await signalingExport(type,current.generation),name),()=>offline()||!current.generation);
  }
  const file=el('input',{type:'file',accept:'.json,application/json',hidden:true});
  add(tools,'离线查看',()=>file.click());
  file.onchange=async()=>{
    const f=file.files[0];file.value='';
    if(!f||busy)return;
    busy=true;sync();
    try{
      if(f.size>4194304)throw new Error('请选择 4 MiB 以内的 JSON 记录。');
      const rows=JSON.parse(await f.text()).packets;
      if(!Array.isArray(rows)||rows.some(r=>!r||typeof r!=='object'||Array.isArray(r)))throw new Error();
      replay=rows;state.replaceChildren(hint('离线查看 · 刷新状态可返回设备'));notice.textContent='';await read(0);
    }catch(e){notice.textContent=e.message.startsWith('请选择')?e.message:'无法打开该记录文件。';}
    finally{busy=false;sync();}
  };
  const screen=settingsPage(card('设备状态',state,
    supports('signaling_start')?[field('记录模式',filter),field('持续时间',duration)]:null,
    actions,notice),card('信令记录',list,tools,file,hint('离线查看只在本机打开已解析的 JSON 文件。')));
  screen.classList.add('signaling-view');
  busy=true;sync();
  refresh().catch(e=>notice.textContent=e.message).finally(()=>{busy=false;sync();});
  return screen;
}
