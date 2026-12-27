import {el,card,hint,settingRow,settingsPage} from './ui.js';
import {bindingMacs,clientMac} from './client-address.js';
import {patchReadings} from './readings.js';

const expiryFormat=new Intl.DateTimeFormat('zh-CN',{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit',hour12:false});

function expiryText(value) {
  if (value === '0' || value === 0) return '永久租约';
  if (!/^\d+$/.test(String(value))) return '';
  const end = new Date(Number(value) * 1000);
  if (!Number.isFinite(end.getTime())) return '';
  return expiryFormat.format(end)+' 到期';
}

export function addressDirectory(data,state,fromLan) {
  const search=el('input',{type:'search',name:'binding-search',value:state.query,placeholder:'搜索名称、IP 或 MAC','aria-label':'搜索地址绑定与租约'});
  const choices=el('div',{class:'client-scopes address-scopes',role:'group','aria-label':'地址记录类型'});
  const lists=el('div',{class:'router-list address-list'});
  const labels={leases:'当前租约',bindings:'固定地址'};
  const queryLink=(params={})=>{
    const query=new URLSearchParams(params);
    if(fromLan)query.set('from','lan');
    return '#internet/lan/binding'+(query.size?'?'+query:'');
  };
  const add=el('a',{class:'btn',href:queryLink()},'新增绑定');
  const notice=hint('租约来源未确认，可能还有未显示的记录。');
  const buttons={};
  for (const [key,label] of Object.entries(labels)) {
    const count=el('span');
    const control=el('button',{type:'button',onclick:()=>{state.tab=key;paint();}},label,count);
    buttons[key]={control,count};choices.append(control);
  }
  const toolbar=el('div',{class:'address-toolbar'},choices,el('div',{class:'list-toolbar'},search,add));
  const screen=settingsPage(toolbar,card(null,lists,notice));
  screen.classList.add('address-directory');
  let byMac;
  function paint() {
    const tab=state.tab,records=data[tab],term=state.query.trim().toLocaleLowerCase();
    const matches=Array.isArray(records)?records.filter(row=>[row.name,row.ipaddr,...bindingMacs(row)].some(v=>String(v||'').toLocaleLowerCase().includes(term))):[];
    for(const [key,{control,count}] of Object.entries(buttons)) {
      control.setAttribute('aria-pressed',String(key===tab));
      count.textContent=Array.isArray(data[key]) && (key!=='leases'||data.leases_available===true||data[key].length)?String(data[key].length):'—';
    }
    notice.hidden=tab!=='leases'||(data.leases_available===true&&Array.isArray(records));
    const rows=matches.map(row=>{
      const title=row.name&&row.name!=='*'?row.name:'未命名设备';
      if(tab==='bindings')return settingRow(title,queryLink({id:row.id}),'monitor-smartphone',row.ipaddr,bindingMacs(row).join(' · '));
      const mac=clientMac(row.mac),bound=byMac.get(mac)||[];
      if(!mac||bound.length>1||!Array.isArray(data.bindings))return el('div',{class:'readonly-rule'},el('div',{},el('strong',{},title),el('small',{},[row.ipaddr,expiryText(row.expires),!mac?'设备标识无效':bound.length>1?'绑定冲突':'绑定状态未知'].filter(Boolean).join(' · '))));
      const action=!bound.length?'设置固定地址':bindingMacs(bound[0]).length>1?'查看共享绑定':'编辑固定地址';
      const metadata=el('span',{class:'lease-meta'},el('span',{},mac),el('span',{},[expiryText(row.expires),action].filter(Boolean).join(' · ')));
      return settingRow(title,queryLink({device:mac}),'monitor-smartphone',row.ipaddr,metadata);
    });
    if(!rows.length && (tab!=='leases'||notice.hidden||term)) {
      const text=!Array.isArray(records)?'暂时无法读取地址记录。':term?'没有匹配的记录。':tab==='bindings'?'尚未设置固定地址。':'当前没有 DHCP 租约。';
      rows.push(el('div',{class:'list-empty'},hint(text)));
    }
    const hadFocus=lists.contains(document.activeElement);
    const next=lists.cloneNode(false);
    next.append(...rows);
    patchReadings(lists,next);
    if(hadFocus&&!lists.contains(document.activeElement))search.focus({preventScroll:true});
  }
  function update(next) {
    data=next;byMac=new Map();
    for(const row of data.bindings||[])for(const mac of new Set(bindingMacs(row).map(clientMac).filter(Boolean))){
      if(!byMac.has(mac))byMac.set(mac,[]);
      byMac.get(mac).push(row);
    }
    paint();
  }
  search.addEventListener('input',()=>{state.query=search.value;paint();});
  screen.updateAddressRecords=update;
  update(data);return screen;
}
