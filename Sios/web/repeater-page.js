import {actionRow, badge, button, card, el, field, hint, icon, iconButton,
  passwordField, select, settingsPage, statusList} from './ui.js';
import {wifiInputErrors} from './validation.js';

const bandNames = {'2g':'2.4 GHz', '5g':'5 GHz'};
const securityNames = {none:'开放网络', psk2:'WPA2', sae:'WPA3', 'sae-mixed':'WPA2 / WPA3'};
const lineUses = {primary:'优先使用', backup:'仅作备用'};
const phases = {
  waiting_for_lease:'等待连接与取址', missing_gateway:'上游缺少网关',
  subnet_conflict:'网段冲突', address_ready:'已取得上游地址',
  checking_internet:'正在检查互联网', internet_unreachable:'互联网检测未通过',
  waiting_for_route:'等待出口切换', waiting_for_radio:'等待频段切换', unavailable:'连接状态未知'
};
const bandOf = radio => radio?.band || (radio?.label?.startsWith('2.4 GHz')?'2g':radio?.label?.startsWith('5 GHz')?'5g':'');

function wifiSignal(dbm, label='信号') {
  const strength = dbm >= -55 ? 4 : dbm >= -67 ? 3 : dbm >= -78 ? 2 : 1;
  const description = `${label}：${strength} / 4（${dbm} dBm）`;
  return el('span',{class:'repeater-signal','data-strength':strength,role:'img','aria-label':description,title:description},icon('wifi'));
}

export function repeaterPage(data,{apply,configure,call,refresh}) {
  const radios = new Map((data.devices || []).filter(radio=>bandNames[bandOf(radio)]).map(radio=>[radio.id,radio]));
  const savedBand = data.band || bandOf(radios.get(data.device));
  const connection = data.connection;
  const online = connection?.phase === 'online';
  const state = online ? (connection.allocation > 0 ? '正在上网' : connection.allocation===0?'备用就绪':'互联网可达')
    : phases[connection?.phase] || (data.link===true ? '已取得上游地址' : data.configured ? '等待连接' : '未连接');
  const saved = data.configured ? {ssid:data.ssid,radio:data.device,band:savedBand,security:data.security,channel:data.channel} : null;
  const actionStatus = el('p',{class:'hint form-status repeater-action-status',role:'status'});
  const stop = button('断开中继',()=>void disconnect());
  const edit = button('连接设置',()=>openJoin([saved]));
  const summary = card('中继状态',el('div',{class:'repeater-identity'},
    el('span',{class:'repeater-mark','aria-hidden':'true'},icon('wifi')),
    el('div',{class:'repeater-identity-copy'},el('strong',{},saved?.ssid || '未连接上游 Wi-Fi'),
      el('small',{},saved ? [bandNames[savedBand],data.preferred?'优先使用':'备用线路'].filter(Boolean).join(' · ')
        : '选择附近的 Wi-Fi，让本机通过它上网。')),
    saved ? badge(state,online?'good':'') : null),
    saved && connection?.ipv4 ? statusList([['上游 IP',connection.ipv4],['上游网关',connection.gateway||'未获取']]) : null,
    saved && data.band_reserved && bandNames[savedBand] ? hint(`${bandNames[savedBand]} 正用于中继，本机已暂停在该频段提供 Wi-Fi。`) : null,
    saved && !connection?.can_confirm && connection?.message ? hint(connection.message) : null,
    saved ? el('div',{class:'repeater-current-actions'},radios.has(saved.radio)?edit:null,stop) : null,
    actionStatus);
  summary.classList.add('repeater-current');
  const results = el('div',{class:'repeater-results','aria-label':'扫描结果'});
  const scanStatus = el('p',{class:'hint repeater-scan-status',role:'status'});
  const scanButton = iconButton('重新扫描 Wi-Fi','refresh-cw',()=>void scan());
  const manual = actionRow('其他网络…','手动连接未列出的 Wi-Fi',()=>openJoin());
  manual.classList.add('repeater-manual');
  manual.setAttribute('aria-haspopup','dialog');
  const discovery = card('附近的 Wi-Fi',results,radios.size?manual:null,scanStatus);
  discovery.classList.add('repeater-discovery');
  if(radios.size)discovery.querySelector('.card-header').append(scanButton);
  const screen = settingsPage(summary,discovery);
  screen.classList.add('repeater-page');
  screen.dataset.operation = 'network';

  let scanRequest, closeEditor, connectionPending = false;
  function syncActions() {
    manual.disabled = stop.disabled = edit.disabled = connectionPending;
    scanButton.disabled = !!scanRequest || connectionPending;
    for(const row of results.children)row.disabled = connectionPending || !!scanRequest;
  }

  function matching(network) {
    return saved && network.radio===saved.radio && network.ssid===saved.ssid && network.security===saved.security;
  }

  function networkGroups(networks) {
    const groups=new Map();
    for(const network of networks) {
      if(!groups.has(network.ssid))groups.set(network.ssid,new Map());
      const bands=groups.get(network.ssid);
      const previous=bands.get(network.band);
      // Keep the saved connection or a secured candidate ahead of an open
      // candidate. Scan results already order equal candidates by signal.
      if(!previous || matching(network) ||
        (!matching(previous) && previous.security==='none' && network.security!=='none')) {
        bands.set(network.band,network);
      }
    }
    return [...groups.values()].map(variants=>[...variants.values()]);
  }

  function networkRow(networks) {
    const strongest=networks.reduce((a,b)=>b.signal>a.signal?b:a);
    const current=networks.some(matching);
    const bands=Object.keys(bandNames).filter(band=>networks.some(network=>network.band===band)).map(band=>bandNames[band]);
    const allOpen=networks.every(network=>network.security==='none');
    const anyOpen=networks.some(network=>network.security==='none');
    const securityLabel=allOpen?'开放网络':anyOpen?'部分频段需要密码':'需要密码';
    const row=el('button',{type:'button',class:'setting-row action-row repeater-network','aria-haspopup':'dialog',
      onclick:()=>openJoin(networks)},
      el('span',{class:'setting-copy'},el('bdi',{class:'setting-title'},strongest.ssid),
        el('small',{},[bands.join(' / '),current?'当前网络':null,anyOpen?securityLabel:null].filter(Boolean).join(' · '))),
      el('span',{class:'repeater-network-meta'},allOpen?null:
        el('span',{class:'repeater-lock',role:'img','aria-label':securityLabel,title:securityLabel},icon('lock')),
        wifiSignal(strongest.signal,bands.length>1?'最强频段信号':'信号'),icon('chevron-right')));
    if(current)row.dataset.current='';
    return row;
  }

  async function scan() {
    if(!radios.size || scanRequest || connectionPending)return;
    const request=scanRequest=new AbortController();
    results.setAttribute('aria-busy','true');
    scanStatus.textContent='正在扫描附近的 Wi-Fi…';
    syncActions();
    const byRadio=new Map();
    let unsupported=0;
    const cached=new Set();
    try {
      for(const [id,radio] of radios) {
        try {
          const response=await call('repeater_scan',{radio:id},request.signal);
          if(request.signal.aborted)return;
          if(!Array.isArray(response?.results))continue;
          byRadio.set(id,response.results.filter(row=>typeof row.ssid==='string' && row.ssid &&
            row.band===bandOf(radio) && Object.hasOwn(securityNames,row.security) && Number.isFinite(row.signal))
            .map(row=>({...row,radio:id})));
          if(response.cached===true)cached.add(bandNames[bandOf(radio)]);
          unsupported+=Number(response.unsupported)||0;
        } catch(error) {
          if(request.signal.aborted || error.name==='AbortError' || error.code==='session')return;
        }
      }
      if(!screen.isConnected || request.signal.aborted)return;
      const networks=[...byRadio.values()].flat().sort((a,b)=>b.signal-a.signal || a.ssid.localeCompare(b.ssid));
      results.replaceChildren(...networkGroups(networks).map(networkRow));
      scanStatus.textContent=!byRadio.size?'扫描失败，可以重新扫描或手动连接。':[
        networks.length || byRadio.size<radios.size?'':'附近没有找到可连接的 Wi-Fi。',
        cached.size?Array.from(cached).join('、')+' 显示近期扫描记录，请确认网络仍在附近。':'',
        byRadio.size<radios.size?[...radios].filter(([id])=>!byRadio.has(id))
          .map(([,radio])=>bandNames[bandOf(radio)]).join('、')+' 扫描未完成，请稍后重试。':'',
        unsupported?'已略过加密方式暂不支持的网络。':''
      ].filter(Boolean).join(' ');
    } finally {
      if(scanRequest===request){
        scanRequest=null;
        results.removeAttribute('aria-busy');
        syncActions();
      }
    }
  }

  async function disconnect() {
    if(connectionPending)return;
    connectionPending=true;
    await apply(stop,actionStatus,async()=>{
      syncActions();
      if(await configure('repeater',{enabled:false},data.revision,actionStatus) && screen.isConnected)await refresh();
    });
    connectionPending=false;
    syncActions();
  }

  function openJoin(networks=null) {
    if(connectionPending || closeEditor || (networks && !networks.every(network=>
      radios.has(network.radio) && Object.hasOwn(securityNames,network.security))))return;
    const manualEntry=!networks;
    const secured=networks?.filter(network=>network.security!=='none');
    const preferred=secured?.length?secured:networks;
    const defaultNetwork=networks?.find(matching) || preferred?.reduce((a,b)=>b.signal>a.signal?b:a);
    const candidates=networks?.slice().sort((a,b)=>a.band.localeCompare(b.band) || b.signal-a.signal);
    const choices=[];
    const bands=candidates?.length>1?el('fieldset',{class:'repeater-band-options'},el('legend',{},'中继频段'),
      candidates.map((network,index)=>{
        const control=el('input',{type:'radio',name:'scanned-network',value:String(index),checked:network===defaultNetwork});
        choices.push(control);
        return el('label',{class:'repeater-band-choice'},control,
          el('span',{class:'repeater-band-copy'},el('strong',{},bandNames[network.band]),
            el('small',{},[securityNames[network.security],matching(network)?'当前频段':null].filter(Boolean).join(' · '))),
          wifiSignal(network.signal));
      })):null;
    const dialog=el('dialog',{class:'repeater-dialog','aria-labelledby':'repeater-join-title','aria-describedby':'repeater-band-warning'});
    const ssid=el('input',{name:'ssid',required:true,maxlength:32,autocomplete:'off',autocapitalize:'off',spellcheck:'false'});
    const radio=select('radio',Object.fromEntries([...radios].map(([id,r])=>[id,bandNames[bandOf(r)]])),radios.keys().next().value);
    const security=select('security',securityNames,'psk2');
    const key=el('input',{type:'password',name:'key',autocomplete:'new-password',autocapitalize:'off','aria-label':'Wi-Fi 密码'});
    const secret=passwordField(key,'显示或隐藏 Wi-Fi 密码');
    const password=field('密码',secret);
    const purpose=data.preference_available?select('preferred',lineUses,!saved||data.preferred?'primary':'backup'):null;
    const warningText=el('strong',{id:'repeater-band-warning'});
    const warning=el('aside',{class:'repeater-warning'},warningText,
      el('p',{},'该频段的主网和访客 Wi-Fi 都会暂停，已连接的设备会断开。请先改用其他频段或网线。'),
      el('p',{},'连接后将核对无线关联、地址与上游网段。'));
    const joinStatus=el('p',{class:'form-status',role:'status'});
    const cancel=button('取消',()=>close());
    const join=button('连接',()=>{},{primary:true,submit:true});
    const editor=el('form',{class:'repeater-join dialog-frame'},
      el('header',{class:'dialog-header'},el('h2',{id:'repeater-join-title'},defaultNetwork?el('bdi',{},defaultNetwork.ssid):'加入其他网络'),
        defaultNetwork&&!bands?el('p',{},`${bandNames[defaultNetwork.band]} · ${securityNames[defaultNetwork.security]}`):null),
      el('div',{class:'dialog-body'},manualEntry ? el('div',{class:'repeater-join-fields'},field('Wi-Fi 名称',ssid),field('频段',radio),field('加密方式',security)) : null,
      bands,password,warning,
      purpose?field('线路用途',purpose):null,
      joinStatus),el('div',{class:'actions dialog-footer'},cancel,join));

    const choice=()=>candidates?.[choices.findIndex(control=>control.checked)] || defaultNetwork ||
      {ssid:ssid.value,radio:radio.value,band:bandOf(radios.get(radio.value)),security:security.value};
    let lastCandidate=defaultNetwork;
    function syncFields() {
      const selected=choice(),open=selected.security==='none',retained=matching(selected);
      if(!manualEntry && lastCandidate!==selected) {
        key.value='';
        secret.hide();
        lastCandidate=selected;
      }
      password.hidden=key.disabled=open;
      key.required=!open&&!retained;
      key.placeholder=retained?'留空使用已保存的密码':'输入上游 Wi-Fi 密码';
      if(open){key.value='';secret.hide();}
      const errors=wifiInputErrors({ssid:selected.ssid,key:key.value,security:selected.security,previousSecurity:retained?selected.security:''});
      ssid.setCustomValidity(errors.ssid);
      key.setCustomValidity(open?'':errors.key);
      warningText.textContent=`连接会占用 ${bandNames[selected.band]}，并暂停本机该频段的 Wi-Fi。`;
    }
    function close() {
      if(closeEditor!==close)return;
      closeEditor=null;
      secret.hide();
      key.value='';
      dialog.close();
      dialog.remove();
    }
    closeEditor=close;
    editor.addEventListener('input',syncFields);
    editor.addEventListener('change',syncFields);
    editor.addEventListener('submit',event=>{
      event.preventDefault();
      syncFields();
      if(connectionPending || !editor.reportValidity())return;
      const selected=choice(),origin=location.hash;
      const payload={enabled:true,radio:selected.radio,ssid:selected.ssid,security:selected.security,key:key.value,
        ...(Number.isInteger(selected.channel)?{channel:selected.channel}:{}),
        ...(purpose?{preferred:purpose.value==='primary'}:{})};
      connectionPending=true;
      syncActions();
      void Promise.resolve(apply(join,joinStatus,async()=>{
        const fields=[ssid,radio,security,key,purpose,...choices].filter(control=>control && !control.disabled);
        for(const control of fields)control.disabled=true;
        const approved=()=>dialog.open && screen.isConnected && location.hash===origin;
        let accepted=false;
        cancel.disabled=true;
        try {
          await configure('repeater',payload,data.revision,actionStatus,{joinApproved:approved,onAccepted:()=>{accepted=true;close();}});
          if(accepted && screen.isConnected)await refresh();
        } catch(error) {
          if(!dialog.open)actionStatus.textContent=error.message;
          throw error;
        } finally {
          if(dialog.open){cancel.disabled=false;for(const control of fields)control.disabled=false;syncFields();}
        }
      })).then(()=>{
        if(dialog.open){
          if(!joinStatus.classList.contains('error'))joinStatus.textContent=actionStatus.textContent;
          actionStatus.textContent='';
        }
      }).finally(()=>{
        connectionPending=false;
        syncActions();
      });
    });
    dialog.addEventListener('cancel',event=>{event.preventDefault();close();});
    dialog.append(editor);
    screen.append(dialog);
    syncFields();
    const initialFocus = matchMedia('(pointer: coarse)').matches ? cancel :
      choices.find(control=>control.checked) || (manualEntry ? ssid : key.disabled ? cancel : key);
    initialFocus.autofocus = true;
    dialog.showModal();
  }

  if(!radios.size)scanStatus.textContent='当前没有可用于中继的 2.4 GHz 或 5 GHz 频段。请检查无线设置。';
  let scanned=false;
  screen.mount=()=>{if(!scanned && radios.size){scanned=true;void scan();}};
  screen.dispose=()=>{if(scanRequest){scanned=false;scanRequest.abort();scanRequest=null;}closeEditor?.();};
  return screen;
}
