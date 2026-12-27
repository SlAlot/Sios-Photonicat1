import {feature} from './features.js';
import {card,el,field,formSection,hint,select,settingsPage,settingRow,statusList} from './ui.js';

const path='internet/lan/vlan';
function matrix(ids,native,ports){
  return el('table',{class:'vlan-matrix','aria-label':'各端口 VLAN 标签'},
    el('thead',{},el('tr',{},['VLAN ID',...ports].map(text=>el('th',{scope:'col'},text)))),
    el('tbody',{},ids.map(id=>el('tr',{},el('th',{scope:'row'},id),native.map(n=>{
      const plain=String(n)===String(id);return el('td',{'data-native':plain?'yes':null},plain?'无标签':'带标签');
    })))));
}

export function lanVlanPage(data,route,form){
  const ports=data.ports||['LAN 2','LAN 3'],label=ports.join(' 与 ');
  const management=data.wifi_management?'主 Wi-Fi':'LAN 1 或主 Wi-Fi';
  const ids=data.vids||[],native=data.native||[null,null];
  if(!data.supported||route.base!==path+'/setup')return settingsPage(
    card('端口分配',statusList([[label,!data.supported?'待核实':data.enabled?'VLAN 交换':'主局域网']]),
      data.supported?settingRow('设置端口 VLAN','#'+path+'/setup','vlan-ports','',label+' 的标签分配'):hint(data.reason||'端口配置无法核实。')),
    data.supported&&data.enabled?card('当前标签',matrix(ids,native,ports)):null);

  const enabled=select('enabled',{false:'关闭',true:'开启'},String(data.enabled));
  const list=el('input',{name:'vids',value:ids.join(', '),required:true,maxlength:112,autocomplete:'off',spellcheck:false,placeholder:'例如 10, 20, 30'});
  const saved=native.map((v,i)=>el('input',{name:'native'+(i+2),type:'hidden',value:v??''}));
  const choices=ports.map(()=>select('',{'':'全部带标签'},''));
  choices.forEach((box,i)=>box.addEventListener('input',()=>{saved[i].value=box.value;}));
  const preview=el('div',{}),error=el('p',{class:'hint',id:'vlan-list-note'});
  list.setAttribute('aria-describedby',error.id);
  const tags=formSection('VLAN 分配','每个端口最多一个无标签 VLAN，其余 VLAN 均带标签。',field('允许的 VLAN ID',list),error,
    ...choices.map((box,i)=>field(ports[i]+' 无标签 VLAN',box)),...saved,preview);
  const editor=form('lan_vlan',data,[formSection('交换端口',`${feature("swrt")?"开启后两个网口将专供 VLAN 交换，有线 WAN 暂停。请先连接主 Wi-Fi 管理。":"开启后，"+label+"将离开主局域网。请使用"+management+"管理。"}`,field('启用端口 VLAN',enabled)),tags],()=>({enabled:enabled.value==='true'}),path);
  let last='';
  function update(){
    const on=enabled.value==='true';tags.hidden=!on;
    for(const input of [list,...choices,...saved])input.disabled=!on;
    const tokens=list.value.split(',').map(v=>v.trim());
    const legal=tokens.length<=16&&tokens.every(v=>/^[1-9]\d{0,3}$/.test(v)&&Number(v)<=4094)&&new Set(tokens).size===tokens.length;
    const valid=legal?[...tokens].sort((a,b)=>Number(a)-Number(b)):[];
    const selected=saved.map(v=>v.value);
    const missing=legal&&selected.some(v=>v&&!valid.includes(v));
    const problem=!legal?'填写 1–4094 的整数，以英文逗号分隔，最多 16 个且不可重复。':missing?'所选无标签 VLAN 已移出列表，请重新分配。':'';
    list.setCustomValidity(on?problem:'');list.setAttribute('aria-invalid',String(on&&!!list.value&&!!problem));
    error.textContent=problem||'最多 16 个，以英文逗号分隔。';
    const key=JSON.stringify([valid,selected,on]);if(last===key)return;last=key;
    choices.forEach((box,i)=>{
      const current=selected[i];box.replaceChildren(new Option('全部带标签',''),...valid.map(id=>new Option('VLAN '+id,id)));
      if(current&&!valid.includes(current))box.add(new Option('VLAN '+current+'（不在列表）',current));
      box.value=current;
    });
    preview.replaceChildren(...(on&&legal&&!missing?[matrix(valid,selected,ports)]:[]));
  }
  editor.addEventListener('draftchange',update);editor.addEventListener('change',update);update();
  return settingsPage(card(null,editor));
}
