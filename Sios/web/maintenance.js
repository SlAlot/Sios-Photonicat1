import {el,button,card,icon,settingsPage} from './ui.js';

const readFile=async file=>{
  try{return new TextDecoder('utf-8',{fatal:true}).decode(await file.arrayBuffer());}
  catch{throw new Error('无法读取 UTF-8 格式的 Sios 设置备份。');}
};

const discardUpload=(call,ref)=>ref?.upload
  ?call('settings_backup_upload',{action:'discard',upload:ref.upload}).catch(()=>{}):Promise.resolve();

async function backupFile(call,info,{file,download,total}){
  if(typeof file==='string'&&file)return file;
  if(!/^[a-f0-9]{32}$/.test(download))throw new Error('设备未返回有效的备份文件。');
  try{
    if(!Number.isSafeInteger(total)||total<=0||total>info.max_bytes)
      throw new Error('设备返回的备份大小无效。');
    const encoder=new TextEncoder(),chunks=[];
    for(let offset=0;offset<total;){
      const {chunk,received}=await call('settings_backup_export',{action:'read',download,offset:String(offset)});
      const length=typeof chunk==='string'?encoder.encode(chunk).length:0;
      if(!length||length>8192||received!==offset+length||received>total)
        throw new Error('未下载完整的备份文件，请重试。');
      chunks.push(chunk);offset=received;
    }
    return chunks.join('');
  }finally{
    await call('settings_backup_export',{action:'discard',download}).catch(()=>{});
  }
}

async function backupInput(call,info,file){
  const text=await readFile(file);
  if(file.size<=(info.inline_bytes??12*1024))return {file:text};
  const bytes=new TextEncoder().encode(text),limit=info.chunk_bytes;
  if(!Number.isInteger(limit)||limit<4||limit>8*1024)throw new Error('当前账号或设备不支持上传大备份。');
  const decoder=new TextDecoder('utf-8',{fatal:true,ignoreBOM:true});
  let upload;
  try{
    for(let offset=0;offset<bytes.length;){
      let end=Math.min(offset+limit,bytes.length);
      while(end<bytes.length&&(bytes[end]&0xc0)===0x80)end--;
      const part=await call('settings_backup_upload',{action:'append',...(upload?{upload}:{}),
        offset:String(offset),total:String(bytes.length),chunk:decoder.decode(bytes.subarray(offset,end))});
      if(!/^[a-f0-9]{32}$/.test(part.upload)||upload&&part.upload!==upload||part.received!==end)
        throw new Error('备份暂存未完成，请重新选择文件。');
      upload=part.upload;offset=end;
    }
    if(!upload)throw new Error('备份不包含有效内容。');
    return {upload};
  }catch(error){
    await discardUpload(call,{upload});throw error;
  }
}

function backupDetails(id,title,label,glyph){
  const content=el('div',{class:'backup-scope-content dialog-body',tabindex:0,'aria-labelledby':`${id}-title`});
  const dialog=el('dialog',{id,class:'backup-scope','aria-labelledby':`${id}-title`},
    el('header',{class:'dialog-header'},el('h2',{id:`${id}-title`},title)),content,
    el('div',{class:'actions dialog-footer'},el('button',{class:'btn',type:'button',autofocus:true,onclick:()=>dialog.close()},'关闭')));
  const trigger=el('button',{class:glyph?'btn backup-scope-button':'backup-detail-link',type:'button',
    title:glyph?title:null,'aria-label':glyph?title:null,'aria-haspopup':'dialog','aria-controls':id,
    onclick:()=>dialog.showModal()},glyph?icon(glyph):label);
  dialog.addEventListener('close',()=>trigger.focus({preventScroll:true}));
  return {dialog,trigger,content};
}

const backupItems=entries=>el('ul',{class:'backup-item-list'},entries.map(text=>el('li',{},text)));
const backupTask=(copy,actions)=>el('div',{class:'backup-task'},el('div',{class:'backup-task-copy'},copy),actions);

export function backupPage(info,{call,apply,outlet,confirm,configure,setTheme}){
  const note=outlet(),checkStatus=outlet();
  const report=backupDetails('settings-backup-report','备份结果','查看备份结果');
  report.trigger.hidden=true;
  const save=button('下载备份',()=>apply(save,note,async()=>{
    if(!await confirm('下载 Sios 设置备份？','文件可能含有明文 Wi-Fi 密码、短信转发令牌、AI 密钥或 WireGuard 私钥，请妥善保管。','下载备份')){
      note.textContent='已取消，未生成备份。';return;
    }
    const backup=await call('settings_backup_export');
    const config=JSON.parse(await backupFile(call,info,backup)),{sections=[],skipped=[]}=backup;
    const display={theme:document.documentElement.dataset.theme||'system'};
    try{display.rate=localStorage.getItem('sios-rate-unit')==='bits'?'bits':'bytes';}catch{}
    const file=JSON.stringify({...config,display});
    sections.push('浏览器外观与速率单位');
    const url=URL.createObjectURL(new Blob([file],{type:'application/json'}));
    const link=el('a',{href:url,download:'Sios-settings-'+new Date().toISOString().slice(0,10)+'.json',hidden:true});
    document.body.append(link);link.click();link.remove();setTimeout(()=>URL.revokeObjectURL(url),1000);
    note.textContent='已请求浏览器保存备份。';
    report.content.replaceChildren(
      ...(sections.length?[el('h3',{},`已备份 ${sections.length} 项`),backupItems(sections)]:[]),
      ...(skipped.length?[el('h3',{},`未备份 ${skipped.length} 项`),
        el('ul',{class:'backup-item-list'},skipped.map(({section,reason})=>el('li',{},
          el('strong',{},section),el('small',{},reason))))]:[]));
    report.trigger.hidden=!sections.length&&!skipped.length;
  }),{primary:true,icon:'download'});
  save.disabled=!info.supported||!info.allowed;
  if(save.disabled)note.textContent=info.supported?'当前账号没有导出备份的权限。':'无法确认当前设备板型，备份不可用。';
  const list=info.sections||[];
  const scope=backupDetails('settings-backup-scope','支持的备份项目',null,'info');
  scope.content.append(el('p',{},'不包含系统文件、管理账号、固件或运行记录。'),
    list.length?backupItems(list):el('p',{},'暂未读取到支持的备份项目。'));

  let selected=null,inspection=null,checking=false,display=null;
  const file=el('input',{type:'file',accept:'.json,application/json','aria-label':'选择 Sios 设置备份',
    'aria-describedby':'backup-file-name backup-file-help'});
  const noFile='未选择备份文件';
  const filename=el('p',{id:'backup-file-name',class:'backup-task-title backup-filename'},noFile);
  const restoreDetails=backupDetails('settings-restore-details','待恢复设置','查看恢复项目');
  const reviewTitle=el('strong',{}),notices=el('div',{class:'backup-notices'});
  const inspect=async input=>{
    const r=await call('settings_backup_inspect',input);
    if(!r.revision||!Array.isArray(r.summary)||!r.summary.length)throw new Error('设备未返回有效的检查结果。');
    if(display)r.summary.push('此浏览器的外观与速率单位');
    reviewTitle.textContent=`将恢复 ${r.summary.length} 项设置`;
    restoreDetails.content.replaceChildren(el('p',{},filename.textContent),backupItems(r.summary));
    notices.replaceChildren(
      ...(r.lock_schedule===true?[el('p',{class:'backup-warning'},icon('info'),'将覆盖对应模组的定时锁频和锁小区计划。恢复时不改变当前锁定，已启用的任务从下一个匹配时刻执行。')]:[]),
      ...(r.firewall_off===true?[el('p',{class:'backup-warning'},icon('info'),'恢复后防火墙保护及开机启动都会关闭。')]:[]),
      ...(r.management_address?[el('p',{},el('strong',{},'应用后的管理地址'),el('span',{},r.management_address))]:[]));
    result.hidden=false;selected=input;inspection=r;
  };
  const restore=button('应用',()=>apply(restore,checkStatus,async()=>{
    if(!selected||!inspection)return;
    file.disabled=true;
    try{
      const {revision,management_address:address,firewall_off:firewallOff}=inspection;
      const reconnect=address?`应用后的管理地址：${address}。无线设备可能需要重新连接。`:'应用后网络或 Wi-Fi 可能短时断开。';
      const warning=firewallOff===true?' 此备份将关闭防火墙保护，重启后也不会自动开启。':'';
      if(!await confirm('恢复 Sios 设置？',`${reconnect}仅覆盖列出的设置，不会自动回滚。${warning}${inspection.lock_schedule===true?' 定时锁定将按设备本地时间执行，请核对时区和启用状态。':''}`,'应用')){
        checkStatus.textContent='已取消，未更改任何设置。';return;
      }
      const input=selected;
      const clear=()=>{inspection=null;selected=null;result.hidden=true;};
      try{
        const preferences=display;
        const completed=await configure('settings_restore',firewallOff===true?{...input,allow_firewall_off:true}:input,revision,checkStatus,{onAccepted:clear});
        if(completed&&preferences){
          setTheme(preferences.theme);
          try{if(preferences.rate)localStorage.setItem('sios-rate-unit',preferences.rate);}catch{checkStatus.textContent='设备已恢复，浏览器未保存速率单位。';}
        }
        if(selected===input){clear();await discardUpload(call,input);}
        filename.textContent=noFile;filename.removeAttribute('title');
      }catch(error){
        clear();
        if(error.code==='conflict'){
          try{
            await inspect(input);
            checkStatus.textContent='设备设置已变化，已重新检查备份。请核对后再次应用。';
            return;
          }catch(recheckError){error=recheckError;}
        }
        await discardUpload(call,input);throw error;
      }
    }finally{refresh();}
  }),{primary:true});
  const refresh=()=>{
    restore.disabled=!inspection||checking||Boolean(restore.dataset.pending);
    file.disabled=!info.supported||!info.can_restore||checking||Boolean(restore.dataset.pending);
  };
  const actions=el('div',{class:'backup-actions','data-operation':'settings-restore'},restoreDetails.trigger,restore);
  const result=el('div',{class:'backup-review',hidden:true},backupTask([reviewTitle,notices],actions));
  actions.refreshAvailability=refresh;
  file.addEventListener('change',async()=>{
    const candidate=file.files[0];if(!candidate)return;
    const previous=selected;
    let input;
    file.value='';selected=null;inspection=null;checking=true;refresh();
    filename.textContent=candidate.name;filename.title=candidate.name;result.hidden=true;
    checkStatus.classList.remove('error');checkStatus.textContent='正在检查板型和设置兼容性…';
    try{
      await discardUpload(call,previous);
      if(!candidate.size||candidate.size>info.max_bytes+128)throw new Error('文件为空或超过备份大小上限。');
      display=null;
      let config;
      try{config=JSON.parse(await readFile(candidate));}catch{throw Error('文件不是有效的 Sios JSON 备份。');}
      if(config&&Object.hasOwn(config,'display')){
        const d=config.display;
        if(!['light','dark','system'].includes(d?.theme)||!['bits','bytes',undefined].includes(d.rate))throw Error('备份中的外观设置无效。');
        display={theme:d.theme,rate:d.rate};delete config.display;
      }
      const payload=new Blob([JSON.stringify(config)]);
      if(payload.size>info.max_bytes)throw Error('备份超过设备大小限制。');
      input=await backupInput(call,info,payload);
      await inspect(input);checkStatus.textContent='检查通过，尚未更改设置。';
    }catch(error){
      await discardUpload(call,input);
      checkStatus.classList.add('error');checkStatus.textContent=error.message;
    }finally{checking=false;refresh();}
  });
  refresh();
  const page=settingsPage(
    card('导出 Sios 设置',backupTask([
      el('p',{class:'backup-task-title'},'当前板型',el('strong',{},info.board||'暂未读取')),
      el('p',{class:'backup-caption'},'包含网络、无线、短信转发、Sios-AI 智能助手、面板灯、磁盘保活、通知以及当前浏览器外观和速率单位。不会导出管理员密码。')],
    el('div',{class:'backup-actions','data-operation':'backup-export'},save,scope.trigger)),
    el('div',{class:'backup-feedback'},note,report.trigger),scope.dialog,report.dialog),
    card('恢复 Sios 设置',backupTask([filename,el('p',{id:'backup-file-help',class:'backup-caption'},
      info.can_restore?'仅接受同板型的 Sios 设置备份（.json）。':'当前账号或设备不支持恢复。')],
    el('div',{class:'backup-actions'},el('label',{class:'btn maintenance-file-button'},icon('hard-drive'),'选择备份文件',file))),
    el('div',{class:'backup-feedback'},checkStatus),result,restoreDetails.dialog));
  page.classList.add('backup-page');
  return page;
}
