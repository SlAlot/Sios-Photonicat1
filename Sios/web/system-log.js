import {el,iconButton,settingsPage} from './ui.js';
import {searchInput} from './search-input.js';

const levels=['紧急','警报','严重','错误','警告','通知','信息','调试'];
const sources={kernel:'内核',syslog:'系统服务',internal:'日志服务',unknown:'未知来源'};
const clock=new Intl.DateTimeFormat('zh-CN',{hour:'2-digit',minute:'2-digit',second:'2-digit',hour12:false});
const calendar=new Intl.DateTimeFormat('zh-CN',{year:'numeric',month:'numeric',day:'numeric'});

export function systemLogPage(read){
  let rows=null,scope=null,visible=[],pending=false,active=false;
  const {root,input,clear}=searchInput('搜索日志','搜索日志内容或来源','清除日志搜索');
  const filters=el('div',{class:'client-scopes log-scopes',role:'group','aria-label':'严重程度'});
  const list=el('ol',{class:'log-list','aria-label':'最近系统日志'}),count=el('small',{class:'log-count',role:'status'});
  const status=el('p',{class:'log-status',role:'status'}),empty=el('p',{class:'log-empty'});
  const refresh=iconButton('刷新日志','refresh-cw',load);
  const save=iconButton('导出当前结果','download',()=>{
    if(!visible.length)return;
    const lines=visible.map(r=>`${r.time?new Date(r.time).toISOString():'时间未报告'}\t${r.source}\t${r.level}\t${r.message}${r.truncated?' [已截短]':''}`);
    const url=URL.createObjectURL(new Blob([lines.join('\n')+'\n'],{type:'text/plain;charset=utf-8'}));
    const a=el('a',{href:url,download:'sios-system-log.txt'});document.body.append(a);a.click();a.remove();setTimeout(()=>URL.revokeObjectURL(url),1000);
  });
  const controls=el('div',{class:'log-tools'},root,filters);
  const section=el('section',{class:'log-workspace'},el('header',{class:'log-header'},el('div',{},el('h2',{},'最近记录'),count),el('div',{class:'log-actions'},save,refresh)),controls,status,list,empty);
  const screen=settingsPage(section);screen.classList.add('log-page');
  [[null,'全部'],[4,'警告及以上'],[3,'错误及以上']].forEach(([value,name])=>{
    const chip=el('button',{type:'button','aria-pressed':String(scope===value),onclick:()=>{scope=value;paint();}},name);
    chip.logScope=value;filters.append(chip);
  });
  function paint(){
    controls.hidden=rows===null;for(const chip of filters.children)chip.setAttribute('aria-pressed',String(chip.logScope===scope));
    const query=input.value.trim().toLocaleLowerCase();
    visible=(rows||[]).filter(r=>(scope===null||r.priority!=null&&r.priority<=scope)&&(!query||r.search.includes(query)));
    save.disabled=!visible.length;count.textContent=rows===null?'':`显示 ${visible.length} / ${rows.length} 条`;
    list.replaceChildren(...visible.map(r=>{
      const date=r.time?new Date(r.time):null;
      const stamp=el('time',date?{datetime:date.toISOString()}:{},date?clock.format(date):'时间未报告',date?el('small',{},calendar.format(date)):null);
      return el('li',{},stamp,el('div',{class:'log-entry'},el('div',{class:'log-meta'},el('span',{'data-tone':r.priority==null?'normal':r.priority<=3?'error':r.priority===4?'warn':'normal'},r.level),el('small',{},r.source)),
        el('p',{},r.message||'（空消息）'),r.truncated?el('small',{},'消息已截短'):null));
    }));
    empty.hidden=rows===null||visible.length>0;empty.textContent=rows?.length?'没有匹配的记录':'系统日志暂无记录';
  }
  async function load(){
    if(pending||!active)return;pending=true;refresh.disabled=true;section.setAttribute('aria-busy','true');status.textContent='正在读取系统日志…';status.removeAttribute('data-error');
    try{
      const data=await read();if(!active)return;
      if(data?.allowed===false){rows=null;input.value='';clear.hidden=true;scope=null;paint();status.textContent='此账号没有读取 OpenWrt 系统日志的权限。';return;}
      if(data?.allowed!==true||!Array.isArray(data.entries))throw Error('日志格式不受支持。');
      rows=data.entries.map(r=>{
        const source=sources[r.source]||sources.unknown,priority=Number.isInteger(r.level)&&r.level>=0&&r.level<levels.length?r.level:null,level=levels[priority]||'未知级别';
        return {...r,source,priority,level,search:[r.message,source,r.source,level].join(' ').toLocaleLowerCase()};
      });paint();status.textContent=`${clock.format(new Date())} 读取 · 最近 ${Number.isInteger(data.limit)?data.limit:rows.length} 条 · 本地时间`;
    }catch(err){if(!active)return;
      if(err.code==='session'||err.code==='permission'){rows=null;paint();}
      status.setAttribute('data-error','');status.textContent=(rows!==null?'刷新失败，保留上次读取的记录。':'未能读取日志。')+err.message;
    }finally{if(active){pending=false;refresh.disabled=false;section.removeAttribute('aria-busy');}}
  }
  input.addEventListener('input',paint);paint();screen.mount=()=>{active=true;void load();};screen.refreshCurrent=load;
  screen.dispose=()=>{active=false;rows=null;visible=[];input.value='';list.replaceChildren();};return screen;
}
