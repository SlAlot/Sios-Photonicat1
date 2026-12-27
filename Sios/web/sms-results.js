import {el} from './ui.js';

// Use the same literal matcher in both panes, including for non-ASCII text.
export function smsPattern(value) {
  const text=value.trim();return text?new RegExp(text.replace(/[.*+?^${}()|[\]\\]/g,'\\$&'),'iu'):null;
}

// This index only lives while searching this already-loaded snapshot. Modems
// don't always provide message IDs. Equal records keep their occurrence within
// the conversation; no message body, search term or message ID goes in the URL.
function indexMessages(groups) {
  const records=[];
  for(const [phone,rows] of groups){
    const occurrences=new Map();
    rows.forEach((msg,index)=>{
      const sign=JSON.stringify([phone,msg.timestamp,msg.direction,msg.content]);
      const occurrence=occurrences.get(sign)||0;occurrences.set(sign,occurrence+1);
      const stamp=Date.parse(msg.timestamp||'');
      records.push({key:sign+'#'+occurrence,phone,index,text:msg.content||'',number:msg.phone||'未知号码',
        direction:msg.direction==='outgoing'?'发出':msg.direction==='incoming'?'收到':'',stamp});
    });
  }
  // Known dates newest first. Equal or unavailable times retain source order.
  return records.sort((a,b)=>(Number.isFinite(b.stamp)?b.stamp:-Infinity)-(Number.isFinite(a.stamp)?a.stamp:-Infinity));
}

const batch=20;
const when=new Intl.DateTimeFormat('zh-CN',{year:'numeric',month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit',hourCycle:'h23'});
export function messageResults(open,redraw) {
  let snapshot=null,records=[],term='',matches=[],limit=batch,buttons=new Map(),chosen=null,painted=[];
  const heading=el('h3',{class:'sms-result-heading'},'短信内容');
  const more=el('button',{type:'button',class:'sms-more-results'},'显示更多短信');
  more.addEventListener('click',()=>{const start=limit;limit+=batch;redraw();painted[start]?.node.focus();});
  function mark(phone,index){
    const next=painted.find(item=>item.record.phone===phone&&item.record.index===index)?.node||null;
    if(chosen!==next){chosen?.removeAttribute('aria-current');next?.setAttribute('aria-current','true');chosen=next;}
  }
  function clear(){snapshot=null;records=[];matches=[];term='';limit=batch;buttons.clear();painted=[];mark(null,-1);}
  function render(groups,query,disabled){
    const changed=snapshot!==groups;
    if(changed){snapshot=groups;records=indexMessages(groups);}
    if(changed||query!==term){
      if(query!==term){limit=batch;mark(null,-1);}
      term=query;const pattern=smsPattern(query);matches=records.filter(r=>pattern.test(r.text));
    }
    const pattern=smsPattern(query),next=new Map();painted=[];
    for(const record of matches.slice(0,limit)){
      let item=buttons.get(record.key);
      if(!item){
        const name=el('strong'),time=el('time'),snippet=el('span',{class:'sms-result-excerpt'});
        const node=el('button',{type:'button',class:'sms-result'},el('span',{class:'sms-result-byline'},name,time),snippet);
        item={node,name,time,snippet};node.addEventListener('click',()=>open(item.record,node));
      }
      item.record=record;item.node.disabled=disabled;item.node.dataset.phone=record.phone;
      if(item.query!==query){
        item.query=query;item.name.textContent=record.number;
        const valid=Number.isFinite(record.stamp),date=valid?new Date(record.stamp):null;
        if(date)item.time.dateTime=date.toISOString();else item.time.removeAttribute('datetime');
        item.time.textContent=[record.direction,valid?when.format(date):'时间未提供'].filter(Boolean).join(' · ');
        const hit=pattern.exec(record.text),start=Math.max(0,hit.index-14),end=hit.index+hit[0].length;
        item.snippet.replaceChildren((start?'…':'')+record.text.slice(start,hit.index),el('mark',{},hit[0]),record.text.slice(end,end+90)+(record.text.length>end+90?'…':''));
      }
      next.set(record.key,item);painted.push(item);
    }
    buttons=next;if(chosen&&!painted.some(item=>item.node===chosen)){chosen.removeAttribute('aria-current');chosen=null;}
    const nodes=painted.length?[heading,...painted.map(item=>item.node)]:[];
    if(matches.length>limit){more.textContent=`再显示 ${Math.min(batch,matches.length-limit)} 条`;nodes.push(more);}
    return {nodes,count:matches.length};
  }
  return {render,clear,mark};
}
