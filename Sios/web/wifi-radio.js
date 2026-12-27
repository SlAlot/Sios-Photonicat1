import {el,button,card,field,hint,settingRow,settingsPage,statusList} from './ui.js';
import {acceptDraft,discardDraft,hasFormDraft,hasDraftConflict,retainDraft} from './drafts.js';

const channelText=s=>s==='auto'?'自动':s?'信道 '+s:'未报告';
const mhz=s=>/^(?:EHT|HE|VHT|HT)(20|40|80|160|320)$/.exec(s||'')?.[1];
const saved=r=>[channelText(r.channel),mhz(r.mode)?mhz(r.mode)+' MHz':r.mode].filter(Boolean).join(' · ');
function observation(r,overview){
  const profiles=new Set(r.profiles?.map(p=>p.id)),ifs=r.interfaces||[];
  const candidates=(overview?.lan?.observed_radios||[]).filter(a=>profiles.has(a.id)&&a.band===r.band&&ifs.some(i=>i.id===a.id&&i.name===a.interface));
  const kernel=r.runtime, sample=candidates[0];
  const conflict=candidates.some(a=>a.channel!==sample.channel||a.mode!==sample.mode) || !!(sample&&kernel&&(sample.channel!==kernel.channel||Number(mhz(sample.mode))!==kernel.width));
  const v=sample?{channel:sample.channel,width:mhz(sample.mode)}:kernel;
  return {text:conflict?'读数待核对':v?channelText(v.channel)+' · '+v.width+' MHz':'暂未取得读数', conflict};
}
const radioLabel=(r,labels,rows)=>`${labels[r.band]||r.band||'无线电'}${rows.filter(o=>o.band===r.band).length>1?' · '+r.id:''}`;
export function radioPage(data,overview,route,ctx){
  const {bandLabels,regionUrl}=ctx;
  if(route.base==='wifi/radios'){
    const band=/^wifi\/([256]g)$/.exec(route.parent)?.[1];
    const context=band?'?'+new URLSearchParams({from:route.id}):'';
    const rows=data.radios.filter(r=>!band||r.band===band).map(r=>settingRow(radioLabel(r,bandLabels,data.radios),'#wifi/radio/'+r.id+context,'wifi','',
      '正在使用：'+observation(r,overview).text+'；已设置：'+saved(r)));
    return settingsPage(card('选择频段',rows.length?rows:hint('未找到已配置的无线电。')));
  }
  const id=route.base.split('/')[2],page=settingsPage();
  function paint(next,observed,message='',blocked=false){
    const r=next.radios.find(x=>x.id===id);
    if(!r){page.replaceChildren(card('无线电不可用',hint('设备的无线配置已变化，请返回重新选择。')));return;}
    const sample=observation(r,observed),title=radioLabel(r,bandLabels,next.radios),names=r.profiles?.map(x=>x.ssid||'未命名网络')||[];
    const readings=[['正在使用',sample.text],['已设置',saved(r)]];
    if(r.native_regulatory){
      const actual=r.effective_country||'未报告';
      readings.push(['无线地区',r.country&&r.country!==actual?actual+'（设置 '+r.country+'）':actual]);
    }
    const info=card(title+' 无线电',statusList(readings));
    if(!r.native_regulatory) info.querySelector('.card-header').append(el('small',{class:'radio-region'},'监管地区：'+(r.country||'未报告')));
    const status=ctx.outlet();status.textContent=message;
    const denial=blocked?message:next.allowed!==true?'此账号只能查看无线电。':sample.conflict?'缓存和无线电的运行读数不一致，请刷新后再调整。':r.reason||(!Object.keys(r.options||{}).length?'没有已核实的可用组合。':'');
    const edit=denial?card('信道设置',hint(denial)):editor(next,r,status,ctx,paint);
    if(message&&!denial)status.textContent=message;
    const impact=card('共用此频段的网络',names.length?el('ul',{class:'radio-ssids'},names.map(name=>el('li',{},name))):hint('未找到 AP 配置。'));
    page.replaceChildren(el('div',{class:'radio-workspace'},info,edit,impact));
  }
  paint(data,overview);return page;
}
function editor(data,r,status,{apply,configure,call},paint){
  const options=r.options,mode=el('select',{name:'mode'}),channel=el('select',{name:'channel'});
  const opt=(label,value,disabled=false)=>el('option',{value,disabled},label);
  const modes=Object.keys(options).filter(w=>Array.isArray(options[w])&&options[w].length).map(w=>(r.mode_prefix||'HE')+w);
  const choices=m=>options[mhz(m)]||[];
  mode.append(...modes.map(m=>opt(mhz(m)+' MHz',m)));if(!modes.includes(r.mode))mode.append(opt((r.mode||'未报告')+'（当前设置）',r.mode,true));mode.value=r.mode;
  const all=new Set([r.channel,...Object.values(options).flat()]);channel.append(...[...all].map(v=>opt(channelText(v),v)));channel.value=r.channel;
  const guide=hint(''),submit=button('应用',()=>{},{primary:true,submit:true}),discard=button('放弃修改',reset);
  const form=el('form',{class:'settings-form','data-operation':'wifi-radio','aria-label':'信道设置'},el('div',{class:'form-section'},field('带宽',mode),field('信道',channel),guide),
    el('div',{class:'form-buttons'},submit,discard),status);
  let working=false,requiresRefresh=false;
  status.textContent=retainDraft(form,'wifi-radio:'+r.id,data.revision);
  function filterChannels(want){
    const list=choices(mode.value);channel.replaceChildren(opt('请选择信道','',true),...list.map(ch=>opt(channelText(ch),ch)));
    if(mode.value===r.mode&&!list.includes(r.channel))channel.append(opt(channelText(r.channel)+'（当前设置）',r.channel,true));
    channel.value=[...channel.options].some(o=>o.value===want)?want:'';
    guide.textContent=list.includes('auto')?'选「自动」时，由路由器选择可用信道。':mode.value===r.mode&&r.channel==='auto'?'现有自动配置可以保留；要调整此带宽，请选择一个已核实的固定信道。':'此带宽只列出当前可用的固定信道。';
  }
  function availability(){
    const conflict=hasDraftConflict(form);mode.disabled=channel.disabled=working||requiresRefresh||conflict;
    submit.disabled=working||requiresRefresh||conflict||!choices(mode.value).includes(channel.value)||(mode.value===r.mode&&channel.value===r.channel);
    discard.hidden=!hasFormDraft(form)&&!conflict;discard.disabled=working||requiresRefresh;
  }
  function reset(){discardDraft(form);mode.value=r.mode;filterChannels(r.channel);acceptDraft(form,data.revision);status.textContent='已恢复到设备设置。';availability();}
  filterChannels(channel.value);availability();form.refreshAvailability=availability;
  mode.addEventListener('input',()=>filterChannels(channel.value));form.addEventListener('draftchange',availability);form.addEventListener('change',availability);
  form.addEventListener('submit',e=>{e.preventDefault();if(submit.disabled)return;
    const payload={radio:r.id,mode:mode.value,channel:channel.value};
    void apply(submit,status,async()=>{working=true;availability();try{
      if(!await configure('wifi_radio',payload,data.revision,status))return;
      acceptDraft(form);requiresRefresh=true;
      let fresh;try{fresh=await call('wifi_radios');if(!Array.isArray(fresh?.radios))throw new Error();}
      catch{status.textContent='配置已写入，尚未取得最新读数。请刷新状态，不要重复提交。';return;}
      const rr=fresh.radios.find(x=>x.id===r.id),match=rr?.mode===payload.mode&&rr.channel===payload.channel;
      // wlmb still has the old sample. Read the new value from the kernel.
      paint(fresh,null,match?'设备已读回新配置。':'配置已写入，但回读与提交不一致，请刷新后核对。',!match);
    }catch(error){if(['conflict','unsupported','permission'].includes(error.code)){requiresRefresh=true;status.textContent=error.message+' 请刷新状态，草稿已保留。';return;}throw error;}
    finally{working=false;availability();}});
  });
  return card('信道设置',form);
}
