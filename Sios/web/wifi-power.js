import {writable} from './features.js';
import {el,card,hint,settingsPage} from './ui.js';

// A switch reflects the saved profile flag; only a confirmed readback changes it.
export function wifiPowerPage(initial,{bandLabels,wirelessState,outlet,apply,call,configure,band}){
  const status=outlet(),root=el('div',{class:'wifi-power-list'}),items=new Map();
  const note=hint(''),empty=hint('没有可管理的主网 SSID。');
  let rows=[],allowed=writable('wifi_power')&&initial?.allowed===true,working=false,unverified=false;
  const editable=r=>allowed&&!r.repeater_reserved&&!r.region_blocked&&typeof r.profile_enabled==='boolean'&&(r.radio_enabled===true||r.radio_can_start)&&!!r.config_revision;
  function paint(next){
    if(band)next=next.filter(r=>r.band===band);
    rows=next;
    const ids=new Set(next.map(r=>r.section)),names=new Map();
    const key=r=>JSON.stringify([r.band,r.ssid]);
    for(const r of next)names.set(key(r),(names.get(key(r))||0)+1);
    for(const [id,item] of items)if(!ids.has(id)){item.node.remove();items.delete(id);}
    let cursor=root.firstElementChild;
    for(const row of next){
      let item=items.get(row.section);
      if(!item){
        const title=el('strong'),detail=el('small'),toggle=el('button',{class:'ios-switch',type:'button',role:'switch'},el('span',{class:'switch-track','aria-hidden':'true'},el('span')));
        const node=el('label',{class:'switch-row'},el('span',{class:'switch-copy'},title,detail),toggle);
        item={node,title,detail,toggle};items.set(row.section,item);
        toggle.addEventListener('click',()=>{if(!working&&!unverified)void apply(toggle,status,()=>change(row.section));});
      }
      const band=bandLabels[row.band]||row.band||'频段未知',name=row.ssid||'未命名网络';
      item.title.textContent=name;
      const disambiguate=names.get(key(row))>1?' · '+row.section:'';
      const state=row.region_blocked?'中国大陆地区停用 6 GHz':row.repeater_reserved?'频段正用于 Wi-Fi 中继':
        [row.radio_enabled===false?'无线电已关闭':row.radio_enabled!==true?'无线电状态未知':row.profile_enabled==null?'启停配置未知':row.profile_enabled?'配置已启用':'配置已停用',row.active==null?'运行状态未知':wirelessState(row.active)].join(' · ');
      item.detail.textContent=band+disambiguate+' · '+state;
      item.toggle.setAttribute('aria-label',band+' · '+name+disambiguate);
      item.toggle.setAttribute('aria-description',state);
      item.toggle.setAttribute('aria-busy', String(working && !unverified && editable(row)));
      item.toggle.disabled=working||unverified||!editable(row);
      item.toggle.hidden=typeof row.profile_enabled!=='boolean';item.toggle.setAttribute('aria-checked',String(row.enabled===true));
      if(item.node!==cursor)root.insertBefore(item.node,cursor);cursor=item.node.nextElementSibling;
    }
    empty.hidden=!!next.length;
    note.textContent=allowed?'只更改所选主网络的设置，访客网络保持原配置。':'此账号只能查看主网状态。';
    note.hidden=!next.length&&allowed;
  }
  async function change(id){
    const row=rows.find(r=>r.section===id);if(!row||!editable(row)||working||unverified)return;
    working=true;paint(rows);const want=row.enabled!==true;
    try{
      if(!await configure('wifi_power',{section:id,enabled:want},row.config_revision,status))return;
      unverified=true;
      try{const response=await call('wifi_power'),fresh=response.profiles;
        if(!Array.isArray(fresh))throw new Error();
        allowed=response.allowed===true;paint(fresh);unverified=fresh.find(r=>r.section===id)?.enabled!==want;
        status.textContent=unverified?'配置回读与预期不一致。请刷新状态。':'已读回主网启停状态。';
      }catch{status.textContent='尚未取得最新读数。请刷新状态，不要重复提交。';}
    }finally{working=false;paint(rows);}
  }
  const screen=settingsPage(card('主网络',root,empty,status),note);
  const group=root.parentElement;group.dataset.operation='network';group.refreshAvailability=()=>paint(rows);
  paint(initial.profiles);return screen;
}
