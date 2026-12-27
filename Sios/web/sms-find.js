import {foldMotion} from './motion.js';
import {el,button,iconButton} from './ui.js';
import {searchInput} from './search-input.js';
import {smsPattern} from './sms-results.js';

export function conversationFind(messages,onMatch){
  const {root,input,clear}=searchInput('查找当前会话内容','查找当前会话','清除查找内容');
  const status=el('span',{role:'status'});
  const previous=iconButton('上一条','arrow-up',()=>move(-1)),next=iconButton('下一条','arrow-down',()=>move(1));
  const done=button('完成',()=>close(true));done.setAttribute('aria-label','结束会话内查找');
  const controls=el('div',{class:'sms-find-controls'},status,previous,next,done);
  const term=el('span'),edit=el('button',{type:'button',class:'sms-result-term',onclick:editQuery,title:'编辑会话内关键词'},term,el('small',{},'编辑'));
  const bar=el('div',{class:'sms-match-bar',role:'group',id:'sms-thread-find','aria-label':'会话内搜索结果',hidden:true},edit,root,controls);
  const animateBar=foldMotion(bar);
  const toggle=iconButton('查找当前会话','search',()=>{
    if(mode==='edit'){close(true);return;}
    editQuery();
  });toggle.hidden=true;toggle.setAttribute('aria-controls',bar.id);toggle.setAttribute('aria-expanded','false');
  let mode='',rows=[],hits=[],active=null,marked='',anchor=null;
  function editQuery(){if(!mode)remember();mode='edit';update();input.focus({preventScroll:true});input.select();}
  function remember(){
    const top=messages.getBoundingClientRect().top;
    const node=[...messages.children].find(n=>n.getBoundingClientRect().bottom>top);
    anchor={node,offset:node?node.getBoundingClientRect().top-top:0,scroll:messages.scrollTop,
      end:messages.scrollHeight-messages.clientHeight-messages.scrollTop<3};
  }
  function unmark(){
    if(!active)return;
    const bubble=active.querySelector('.sms-bubble');bubble.textContent=bubble.textContent;
    active.classList.remove('sms-search-hit');active=null;marked='';
  }
  function close(returnFocus=false,restorePosition=true){
    const position=anchor;
    anchor=null;
    unmark();mode='';rows=[];hits=[];input.value='';clear.hidden=true;toggle.setAttribute('aria-expanded','false');onMatch(-1);
    if(returnFocus)toggle.focus({preventScroll:true});
    animateBar(false,{immediate:!returnFocus,done:()=>{
      if(!restorePosition||!position)return;
      if(position.end)messages.scrollTop=messages.scrollHeight;
      else if(position.node&&messages.contains(position.node))messages.scrollTop+=position.node.getBoundingClientRect().top-messages.getBoundingClientRect().top-position.offset;
      else messages.scrollTop=position.scroll;
    }});
  }
  function select(node,rx,scroll){
    if(active!==node||marked!==input.value){
      unmark();
      if(node){
        active=node;marked=input.value;node.classList.add('sms-search-hit');
        const bubble=node.querySelector('.sms-bubble'),text=bubble.textContent,parts=[];
        let start=0;
        for(const hit of text.matchAll(new RegExp(rx.source,'giu'))){
          parts.push(text.slice(start,hit.index),el('mark',{},hit[0]));start=hit.index+hit[0].length;
        }
        bubble.replaceChildren(...parts,text.slice(start));
      }
    }
    const index=hits.indexOf(node);
    const label=node?`匹配短信 ${index+1} / ${hits.length}`:input.value.trim()?'没有匹配的短信':'';
    if(status.textContent!==label)status.textContent=label;
    onMatch(mode==='inbox'?rows.indexOf(node):-1);
    previous.hidden=next.hidden=hits.length<2;previous.disabled=index<=0;next.disabled=index<0||index>=hits.length-1;
    if(scroll&&node)messages.scrollTop+=node.getBoundingClientRect().top-messages.getBoundingClientRect().top-12;
  }
  function update(scroll=false,preferredIndex=-1){
    if(!mode)return;
    clear.hidden=!input.value;toggle.setAttribute('aria-expanded','true');
    root.hidden=mode==='inbox';edit.hidden=!root.hidden;
    if(term.textContent!==input.value)term.textContent=input.value;
    edit.setAttribute('aria-label','编辑会话内关键词：'+input.value);
    const rx=smsPattern(input.value);rows=[...messages.querySelectorAll('.sms-message')];hits=rx?rows.filter(n=>rx.test(n.querySelector('.sms-bubble').textContent)):[];
    const preferred=rows[preferredIndex];
    animateBar(true);
    select(preferred&&hits.includes(preferred)?preferred:hits.includes(active)?active:hits.at(-1),rx,scroll);
  }
  function move(delta){const node=hits[hits.indexOf(active)+delta];if(node)select(node,smsPattern(input.value),true);}
  input.addEventListener('input',()=>{mode='edit';update(true);});
  bar.addEventListener('keydown',e=>{
    if(e.isComposing||e.keyCode===229)return;
    if(e.key==='Escape'){e.preventDefault();close(true);}
    else if(e.target===input&&e.key==='Enter'){e.preventDefault();move(e.shiftKey?-1:1);}
  });
  return {bar,toggle,close,update,fromInbox(value,opening=false,index=-1){
    if(!opening&&mode!=='inbox')return;
    if(!value.trim()){close();return;}
    if(opening)remember();mode='inbox';input.value=value;update(opening,index);
  }};
}
