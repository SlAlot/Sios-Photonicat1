import {el, icon, button} from './ui.js';

// Drop expired rows before ordering survivors. Prepending history then leaves all
// surviving bubbles (including their text selection and focus) in the document.
export function orderRows(parent, nodes) {
  const keep = new Set(nodes);
  for (const child of Array.from(parent.children)) if (!keep.has(child)) child.remove();
  let next = parent.firstElementChild;
  for (const node of nodes) {
    if (node !== next) parent.insertBefore(node, next);
    next = node.nextElementSibling;
  }
}

const dayFormat = new Intl.DateTimeFormat('zh-CN', {year:'numeric', month:'numeric', day:'numeric'});
const timeFormat = new Intl.DateTimeFormat('zh-CN', {hour:'2-digit',minute:'2-digit'});

function messageNode(msg, stamp) {
  const outgoing = msg.direction === 'outgoing';
  const body = msg.content || '—';
  const time = Number.isFinite(stamp) ? timeFormat.format(stamp) : msg.timestamp;
  const detail=[outgoing?'发出':'收到',time].filter(Boolean).join(' · ');
  const ids=(Array.isArray(msg.ids)?msg.ids:[msg.id]).filter(Number.isInteger).join(',');
  return el('article', {class:'sms-message','data-direction':outgoing?'outgoing':'incoming','data-ids':ids,'aria-label':detail,title:detail},
    el('div', {class:'sms-bubble-line'},el('input',{type:'checkbox',class:'sms-pick','aria-label':detail+' · '+body}),el('p', {class:'sms-bubble'}, body)),
    el('div', {class:'sms-message-meta','aria-hidden':'true'},detail));
}

export function smsTimeline(messages, copy, beginSelection, remove) {
  const latest = el('button',{type:'button',class:'sms-latest',hidden:true},icon('arrow-down'),'查看最新短信');
  const region = el('div',{class:'sms-transcript'},messages,latest);
  let selecting=false,epoch=0;
  const selectionCount=el('span',{role:'status'});
  const toggle=button('选择',()=>setSelection(!selecting,true));
  toggle.classList.add('sms-select');toggle.setAttribute('aria-label','选择短信');toggle.setAttribute('aria-pressed','false');toggle.hidden=true;
  const cancel=button('取消',()=>setSelection(false,true));
  const copySelected=button('复制',async()=>{
    const owner=epoch,text=checked().map(input=>input.nextElementSibling.textContent).join('\n');
    if(text&&await copy(text)&&owner===epoch)setSelection(false,true);
  },{icon:'copy'});
  const selectAll=button('全选',()=>{
    const all=[...messages.querySelectorAll('.sms-pick')],every=all.length&&all.every(input=>input.checked);
    all.forEach(input=>{input.checked=!every;});recount();
  });
  const removeSelected=button('删除',async()=>{
    const owner=epoch,nodes=checked().map(input=>input.closest('.sms-message'));
    const ids=[...new Set(nodes.flatMap(node=>(node?.dataset.ids||'').split(',')).filter(Boolean).map(Number))];
    if(ids.length&&await remove(ids,nodes.length)&&owner===epoch)setSelection(false,true);
  },{danger:true});
  removeSelected.hidden=typeof remove!=='function';
  const selectionBar=el('div',{class:'sms-selection-bar',role:'group','aria-label':'所选短信',hidden:true},el('div',{class:'sms-selection-group'},cancel,selectAll),selectionCount,el('div',{class:'sms-selection-group'},copySelected,removeSelected));
  function checked(){return [...messages.querySelectorAll('.sms-pick:checked')];}
  function recount(){const n=checked().length;selectionCount.textContent='已选 '+n+' 条';copySelected.disabled=!n;removeSelected.disabled=!n;}
  function setSelection(on,focus=false){
    if(on&&!selecting)beginSelection();
    epoch++;selecting=on;region.toggleAttribute('data-selecting',on);selectionBar.hidden=!on;toggle.setAttribute('aria-pressed',String(on));
    if(!on)for(const input of checked())input.checked=false;
    else recount();
    if(focus)(on?cancel:toggle).focus({preventScroll:true});
  }
  messages.addEventListener('change',e=>{if(selecting&&e.target.matches('.sms-pick'))recount();});
  messages.addEventListener('click',e=>{const bubble=e.target.closest('.sms-bubble');if(selecting&&bubble&&!getSelection()?.toString())bubble.previousElementSibling.click();});
  const escape=e=>{if(e.key==='Escape'&&selecting){e.preventDefault();setSelection(false,true);}};
  region.addEventListener('keydown',escape);selectionBar.addEventListener('keydown',escape);
  const nearEnd = () => messages.scrollHeight - messages.clientHeight - messages.scrollTop < 28;
  latest.addEventListener('click',()=>{
    messages.scrollTop = messages.scrollHeight;
    messages.focus({preventScroll:true});
    latest.hidden = true;
  });
  messages.addEventListener('scroll',()=>{if (nearEnd()) latest.hidden = true;},{passive:true});
  let renderedThread, previous = new Map();

  function render(thread, rows, emptyText) {
    const sameThread = thread === renderedThread;
    if(!sameThread||!rows.length)setSelection(false);
    toggle.hidden=!rows.length;
    const old = sameThread ? previous : new Map();
    const occurrences = new Map(), daySections = new Map(), next = new Map();
    let lastDay = '', lastMessage, runStart, lastDirection;
    const groupLayout=[];
    for (const msg of rows) {
      const stamp = Date.parse(msg.timestamp || '');
      const day = Number.isFinite(stamp) ? dayFormat.format(stamp) : '时间未提供';
      // Some modem snapshots have no durable message ID, and two identical
      // records can be legitimate. Include their occurrence within this thread.
      const signature = JSON.stringify([msg.timestamp,msg.direction,msg.content]);
      const occurrence = occurrences.get(signature) || 0;
      occurrences.set(signature, occurrence+1);
      const key = signature+'#'+occurrence;
      const newDay = day !== lastDay;
      if (newDay) {
        const section = daySections.get(day) || 0;
        daySections.set(day,section+1);
        const dayKey = 'day:'+day+'#'+section;
        next.set(dayKey,old.get(dayKey)||el('p',{class:'sms-date'},day));
        lastDay = day;
      }
      lastMessage = key;
      const node=old.get(key)||messageNode(msg,stamp);
      next.set(key,node);
      const joined=!newDay && msg.direction===lastDirection && stamp>=runStart && stamp-runStart<300000;
      if(joined) groupLayout.at(-1).tail=false;
      else runStart=stamp;
      lastDirection=msg.direction;
      groupLayout.push({node,joined,tail:true,from:runStart,to:stamp});
    }
    if (!rows.length) {
      const empty=old.get('empty')||el('div',{class:'sms-empty'},icon(thread==='__compose__'?'square-pen':'message-square'),el('p'));
      const message=thread==='__compose__'?'填写上方收件号码，在下方输入短信内容即可发送':(emptyText||(thread==null?'选择会话查看短信':'暂无短信'));
      if(empty.lastElementChild.textContent!==message)empty.lastElementChild.textContent=message;
      next.set('empty',empty);
    }
    const nodes = Array.from(next.values());
    if (sameThread && nodes.length === messages.childElementCount && nodes.every((n,i)=>messages.children[i]===n)) return;
    const follow = !sameThread || nearEnd();
    const viewportTop = messages.getBoundingClientRect().top;
    let anchor, offset;
    if (!follow) {
      // DOM is still in its old order. Preserve the first surviving visible row.
      const keep = new Set(nodes);
      for (const node of messages.children) {
        if (!keep.has(node)) continue;
        const rect = node.getBoundingClientRect();
        if (rect.bottom > viewportTop) {anchor=node;offset=rect.top-viewportTop;break;}
      }
    }
    for(const {node,joined,tail,from,to} of groupLayout){
      node.toggleAttribute('data-joined',joined);
      const meta=node.lastElementChild;
      meta.hidden=!tail;
      if(!tail)continue;
      const detail=node.getAttribute('aria-label');
      const first=joined?timeFormat.format(from):'', last=joined?timeFormat.format(to):'';
      const text=first!==last?detail.replace(last,first+'–'+last):detail;
      if(meta.textContent!==text)meta.textContent=text;
    }
    orderRows(messages,nodes);
    if(selecting)recount();
    if (follow) {
      messages.scrollTop = messages.scrollHeight;
      latest.hidden = true;
    } else {
      if (anchor) messages.scrollTop += anchor.getBoundingClientRect().top-viewportTop-offset;
      if (lastMessage && !old.has(lastMessage)) latest.hidden = false;
    }
    renderedThread = thread;
    previous = next;
  }
  return {region,render,toggle,selectionBar,reset:()=>setSelection(false)};
}
