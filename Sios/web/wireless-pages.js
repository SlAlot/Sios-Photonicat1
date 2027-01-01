import {feature,writable} from './features.js';
import {el,button,card,hint,select,field,formSection,passwordField,settingRow,settingsPage,statusList,link} from './ui.js';
import {integratedProfile,managementName,managementUrl,labelValue} from './display.js';
import {patchReadings} from './readings.js';
import {hasDraftConflict,hasFormDraft,rebaseDraft} from './drafts.js';
import {wifiInputErrors} from './validation.js';
import {reconnect} from './recovery.js';

import {shareWifi,closeWifiShare} from './wifi-share.js';
import {wifiPowerPage} from './wifi-power.js';
import {radioPage} from './wifi-radio.js';

const standardNames = {EHT:'Wi-Fi 7', HE:'Wi-Fi 6', VHT:'Wi-Fi 5', HT:'Wi-Fi 4'};
const bandBadges = {'2g':'2.4G', '5g':'5G', '6g':'6G'};
const ssidBytes = new TextEncoder();
function suggestedSsid(profiles, occupied = null) {
  const names = ['2g','5g'].map(band => profiles.find(row => row.band === band)?.ssid?.trim()).filter(Boolean);
  const name = names[0] || 'Sios';
  const base = name.replace(/[ ._-]+(?:2\.4|[256])\s*g(?:hz)?$/i,'') || name;
  if (!occupied) return base;
  const withSuffix = suffix => {
    let head = '';
    for (const char of base) {
      if (ssidBytes.encode(head + char + suffix).length > 32) break;
      head += char;
    }
    return head + suffix;
  };
  let value = withSuffix('-MLO');
  for (let i = 2; occupied.has(value); i++) value = withSuffix('-MLO-' + i);
  return value;
}

const modernWireless = () => integratedProfile() || feature('swrt');
export const isBandPage = route => modernWireless() && /^wifi\/[256]g$/.test(route.base);

const allBands = ['2g','5g','6g'];
const isBandGroupPage = route => integratedProfile() && ['wifi/bands','wifi/pairing'].includes(route.base);
export const readsRadioDetails = route => isBandPage(route) || isBandGroupPage(route);
const activeGroup = rows => rows.some(row=>row.band_group==='tri') ? 'tri' : rows.some(row=>row.band_group==='dual') ? 'dual' : '';

export async function readBand(call, signal) {
  const [profiles, radio] = await Promise.all([
    call('wireless', {}, signal),
    call('wifi_radios', {}, signal).catch(error => {
      if (error.code === 'session' || signal?.aborted) throw error;
      return null;
    })
  ]);
  return {profiles, radio};
}

function radioControls(saved, options, {title='信道与标准',ehtOnly=()=>false}={}) {
  const standard = select('standard',standardNames,'');
  const widths = [20,40,80,160,320];
  const width = select('width',Object.fromEntries(widths.map(n=>[n,n+' MHz'])), '');
  const channel = select('channel',{auto:'自动'}, 'auto');
  for (let i=1;i<=233;i++) channel.append(el('option',{value:String(i)},String(i)));
  const message = hint('');
  const fields = formSection(title,null,field('Wi-Fi 标准',standard),field('频宽',width),field('信道',channel),message);
  const mode = () => standard.value + width.value;
  const initial = radio => {
    const [,prefix='',mhz=''] = /^(EHT|HE|VHT|HT)(\d+)$/.exec(radio?.mode || '') || [];
    return {standard:prefix,width:mhz,channel:radio?.channel === '0' ? 'auto' : radio?.channel || ''};
  };
  const choices = (select, valid) => {
    for (const option of select.options) {
      const unavailable = !valid.includes(option.value);
      if (option.disabled !== unavailable) option.disabled = unavailable;
      if (option.hidden !== unavailable) option.hidden = unavailable;
    }
  };
  let available = false;
  function update(radio, editing=false, changed=false) {
    if (!editing && radio !== undefined) saved = radio;
    const choicesByMode = saved?.modes || {};
    const modes = Object.keys(choicesByMode).filter(mode=>!ehtOnly() || mode.startsWith('EHT'));
    if (changed && ehtOnly() && modes.length && standard.value !== 'EHT') standard.value = 'EHT';
    available = !!options() && modes.length > 0;
    const savedInvalid = saved?.band==='6g' && available &&
      !choicesByMode[saved.mode]?.includes(initial(saved).channel);
    if (available && saved?.band==='6g' && !modes.some(m=>m.startsWith(standard.value)) && !editing)
      standard.value=modes.some(m=>m.startsWith('EHT'))?'EHT':'HE';
    const visibleWidths = widths.map(String).filter(n=>modes.includes(standard.value+n));
    choices(standard,Object.keys(standardNames).filter(prefix=>modes.some(mode=>mode.startsWith(prefix))));
    choices(width,visibleWidths);
    if ((changed || savedInvalid) && !visibleWidths.includes(width.value)) {
      width.value = visibleWidths.filter(n=>Number(n)<=Number(width.value)).at(-1) || visibleWidths.at(-1) || '';
    }
    const channels = choicesByMode[mode()] || [];
    choices(channel,channels);
    if ((changed || savedInvalid) && !channels.includes(channel.value))
      channel.value = channels.includes('auto') ? 'auto' : channels[0] || '';
    // Keep legacy configured values visible while preventing re-submission of an unsupported combination.
    for (const select of [standard,width,channel]) {
      if (select.selectedOptions[0]) select.selectedOptions[0].hidden = false;
    }
    for (const control of [standard,width,channel]) control.disabled = !available;
    const runtime = saved?.runtime;
    message.textContent = !available ? saved?.reason || '暂时无法读取此频段的无线能力。'
      : savedInvalid ? '保存的频宽或信道在当前地区不可用。请先确认并应用所选组合，再启用 6 GHz。'
      : runtime?.channel && runtime?.width ? `当前运行：信道 ${runtime.channel} · ${runtime.width} MHz`
      : '';
    if (available && saved?.band==='2g' && /40$/.test(saved.mode) && Number(runtime?.width)===20)
      message.textContent += '。已设置 40 MHz，当前仅使用 20 MHz。附近网络重叠时可能自动降宽。';
    if (available && initial(saved).channel==='auto' && runtime?.channel)
      message.textContent += ' 自动选信道在无线启动时执行。';
    message.hidden = !message.textContent;
  }
  function adopt(values) {
    standard.value = values.standard;
    width.value = values.width;
    channel.value = values.channel;
  }
  // Reconcile dependents before the draft listener captures the change.
  fields.addEventListener('input',event=>{
    if(event.target===standard || event.target===width) update(undefined,true,true);
  });
  adopt(initial(saved));
  update();
  return {fields,initial,adopt,update,request(radio) {
    const savedChannel = initial(radio).channel;
    if (savedChannel === channel.value && radio?.mode === mode() || !available) return undefined;
    if (ehtOnly() && standard.value!=='EHT' || !saved?.modes?.[mode()]?.includes(channel.value)) return null;
    return {radio:radio.id,mode:mode(),channel:channel.value};
  }};
}

export function wirelessPages({routerUi,errorPage,luci,bandLabels,wirelessState,outlet,apply,runPanel,panelRead,confirm,call,editableDraft,acceptDraft,configure,getSnapshot,security}){
const regionUrl = new URL('admin/network/wireless',new URL(luci,location)).href;
function groupedBandPage(group, showPrompt = false) {
  const title = group === 'tri' ? '三频合一' : '双频合一';
  const message = '请先关闭'+title+'，再单独设置 Wi-Fi。';
  const page = settingsPage(card(title+'已开启',
    el('div',{class:'settings-form'},hint(message),el('div',{class:'actions'},link('打开多频设置','#wifi/bands','wifi')))));
  if (showPrompt) requestAnimationFrame(async ()=>{
    if (page.isConnected && await confirm(title+'已开启',message,'打开多频设置',false,page)) location.hash='#wifi/bands';
  });
  return page;
}

function wifiCodePage(initial) {
  const screen = settingsPage();
  let last;
  const supported = new Set(['none','owe','psk2','sae','sae-mixed']);
  const canShare = row => row.enabled === true && !row.region_blocked &&
    supported.has(row.security) && row.ssid && row.config_revision;
  const codeRow = (row, title = row.ssid) => canShare(row)
    ? shareWifi(title, () => ({
        section: row.section, revision: row.config_revision, security: row.security
      }), title === row.ssid ? '点击显示二维码，用手机相机扫码连接' : row.ssid)
    : statusList([[title || '未命名网络', row.region_blocked ? '当前地区不可用' :
      row.enabled === false ? '未启用' : '暂无法生成二维码']]);

  screen.updateWireless = current => {
    const profiles = current?.profiles;
    if (!Array.isArray(profiles)) return;
    const rows = profiles.filter(row => allBands.includes(row.band));
    const guest = current.guest;
    const guestBands = guest?.enabled && guest.revision
      ? [...new Set(guest.bands || [])].filter(band =>
          ['2g','5g'].includes(band) && guest.password_bands?.includes(band))
      : [];
    const key = JSON.stringify([rows.map(row => [
      row.section,row.band,row.ssid,row.security,row.enabled,row.broadcast,
      row.region_blocked,row.band_group,row.paired,row.config_revision
    ]),guestBands,guest?.revision,guest?.ssid,guest?.enabled,guest?.supported,guest?.unavailable]);
    if (key === last) return;
    if (last != null) closeWifiShare();
    last = key;
    const mode = activeGroup(rows) || (rows.some(row => row.paired) ? 'dual' : '');
    const group = mode ? rows.filter(row => row.band_group === mode ||
      (mode === 'dual' && row.paired && row.band !== '6g')) : [];
    const preferred = group.filter(canShare).sort((a,b) =>
      Number(b.broadcast !== false) - Number(a.broadcast !== false))[0];
    const cards = [];
    if (group.length) {
      const label = mode === 'tri' ? '三频合一' : '双频合一';
      cards.push(card('当前已开启' + label, preferred
        ? codeRow(preferred,'点此显示二维码')
        : hint('合一网络暂不可用')));
    }
    for (const band of allBands) {
      const independent = rows.filter(row => row.band === band && !group.includes(row));
      if (independent.length) cards.push(card(bandLabels[band], independent.map(row => codeRow(row))));
    }
    if (!cards.length) cards.push(card(null,hint('暂无可分享的主网络')));
    const guests = guestBands.map(band => shareWifi(bandLabels[band] + ' 访客 Wi-Fi', () => ({
      section:'sios_guest_' + band, revision:guest.revision
    }),guest.ssid || '点击显示访客二维码'));
    cards.push(card('访客 Wi-Fi', ...guests, guests.length ? null : hint(
      !guest || guest.unavailable ? '暂时无法读取访客网络' :
      guest.supported === false ? '当前模式不支持访客网络' :
      guest.enabled ? '暂无可分享的访客频段' : '访客网络未启用')));
    screen.replaceChildren(...cards);
  };
  screen.dispose = closeWifiShare;
  screen.updateWireless(initial);
  return screen;
}

function wifi(data,details,route) {
  if (route.base === 'wifi/scan') return details.error
    ? errorPage('扫码连接WiFi',details.error) : wifiCodePage(details.data);

  const separateSix = (group,band) => group==='dual' && band==='6g';
  const blocksBand = (group,band) => group && !separateSix(group,band);
  const originBand=/^wifi\/([256]g)$/.exec(route.parent||'')?.[1];
  if(route.base==='wifi/radios'||route.base.startsWith('wifi/radio/')) {
    const target = details.data?.radios?.find(r=>r.id===route.base.split('/')[2]);
    if (integratedProfile() && blocksBand(details.data?.band_group,target?.band||originBand)) return groupedBandPage(details.data.band_group,true);
    return details.error||!Array.isArray(details.data?.radios)?errorPage('信道与带宽',details.error||'暂时无法读取无线电。'):radioPage(details.data,data,route,{bandLabels,outlet,apply,call,configure,confirm,regionUrl});
  }
  if(route.id==='wifi/guest')return routerUi.page('guest',details);
  if(route.base==='wifi/power'){
    const group = integratedProfile() && activeGroup(details.data?.profiles || []);
    if (blocksBand(group,originBand)) return groupedBandPage(group,true);
    return details.error||!Array.isArray(details.data?.profiles)?errorPage('主网启停',details.error||'暂时无法读取主网状态。'):wifiPowerPage(details.data,{bandLabels,wirelessState,outlet,apply,call,configure,band:originBand});
  }
  const flatBand = isBandPage(route);
  const groupPage = isBandGroupPage(route);
  const rows = (flatBand || groupPage ? details.data?.profiles : details.data) || [];
  const group = integratedProfile() && activeGroup(rows);
  const selectedBand = flatBand ? route.base.split('/')[1] :
    route.base.startsWith('wifi/network/') ? rows.find(r=>r.section===route.base.split('/')[2])?.band : null;
  if (blocksBand(group,selectedBand) && (flatBand || route.base.startsWith('wifi/network/') || route.base === 'wifi/shared')) {
    return groupedBandPage(group,true);
  }
  if (!writable('wifi')) {
    if (details.error) return errorPage('无线网络',details.error);
    const band=/^wifi\/([256]g)$/.exec(route.base)?.[1];
    const section=/^wifi\/network\/([^/]+)$/.exec(route.base)?.[1];
    const management=settingRow('打开 '+managementName(),managementUrl(location),'settings','','在设备原有界面修改无线配置');
    if (band || section) {
      const summary=current=>{
        const profile=current.find(row=>row.band===band || row.section===section);
        return profile ? statusList([
          ['网络名称',profile.ssid || '—'],['状态',wirelessState(profile.active)],
          ['信道',labelValue(profile.channel)],['频率',Number.isFinite(profile.frequencyMHz)?profile.frequencyMHz+' MHz':'—']
        ]) : hint('暂未读取到此无线网络。');
      };
      const readings=card(bandLabels[band] || '无线网络',summary(rows));
      const screen=settingsPage(readings,card(null,management));
      screen.updateWireless=current=>patchReadings(readings.querySelector('.group'),el('div',{class:'group'},summary(current?.profiles ?? current)));
      return screen;
    }
    const list=current=>card('主网络',...current.map(row=>settingRow(
      bandLabels[row.band]||row.radio||'Wi-Fi','#wifi/'+(bandLabels[row.band]?row.band:'network/'+row.section),'wifi',wirelessState(row.active),row.ssid || '—')));
    const networks=list(rows);
    const screen=settingsPage(networks,card(null,management));
    screen.updateWireless=current=>patchReadings(networks,list(current));
    return screen;
  }
  const paired = rows.filter(row=>row.paired);
  const primary = paired.find(row=>row.band === '2g');
  const peer = paired.find(row=>row.band === '5g');
  function bandTools(band,mode,profiles){
    const context='?from='+band;
    const selected=profiles.filter(profile=>profile.band===band);
    const radio=selected[0]?.radio_id;
    const direct=typeof radio==='string' && /^[A-Za-z0-9_]{1,64}$/.test(radio) && selected.length===1;
    const radioPath=direct?'#wifi/radio/'+radio+'?'+new URLSearchParams({from:'wifi/'+band}):'#wifi/radios'+context;
    return card('频段管理',settingRow('主网启停','#wifi/power'+context,'wifi','',bandLabels[band]+' 主网络'),
      band!=='6g'&&mode?.supported?settingRow('双频合一',(integratedProfile()?'#wifi/bands':'#wifi/pairing'+context),'wifi',mode.known&&typeof mode.enabled==='boolean'?(mode.enabled?'已开启':'已关闭'):'未确认','2.4 GHz 与 5 GHz 共用名称和密码'):null,
      settingRow('信道与带宽',radioPath,'sliders-horizontal','',bandLabels[band]+' 无线电'));
  }
  if (groupPage) {
    if (details.error || !Array.isArray(rows) || !rows.length) return errorPage('多频设置',details.error || '暂时无法读取主网络。');
    return bandGroupPage(details.data);
  }
  if(route.base==='wifi/pairing' || feature('swrt') && route.base==='wifi/bands'){
    if(details.error)return errorPage('双频合一',details.error);
    const editor=wifiUnify(data?.wifi_bands,rows),screen=settingsPage(editor);
    screen.updateWireless=(current,_manual,overview)=>editor.update(overview?.wifi_bands,current);
    return screen;
  }
  if (route.parent) {
    if (details.error) return errorPage('无线网络',details.error);
    const bandRows = rows.filter(item => route.base === 'wifi/' + item.band);
    if (bandRows.length > 1) {
      const cardFor = profiles => card('选择主网络', profiles.length
        ? profiles.map(row => profileRow(row, null, row.band)) : hint('此频段的主网络已移除。'));
      if (flatBand) {
        const list = cardFor(bandRows);
        const device = bandRows[0].radio_id;
        const controls = bandRows.every(row=>row.radio_id===device) ? radioSettings(details.data.radio,bandRows[0]) : null;
        const page = settingsPage(list,controls);
        page.updateWireless = current => {
          const grouped = activeGroup(current.profiles);
          if (blocksBand(grouped,selectedBand)) {
            page.replaceChildren(...groupedBandPage(grouped).children);
            page.updateWireless = null;
            return;
          }
          const profiles = current.profiles.filter(profile=>profile.band===bandRows[0].band);
          patchReadings(list,cardFor(profiles));
          controls?.update(current.radio,profiles[0]);
        };
        return page;
      }
      const band=bandRows[0].band,tools=bandTools(band,data?.wifi_bands,bandRows);
      const list = cardFor(bandRows), choices = settingsPage(list,tools);
      choices.classList.add('band-choices');
      choices.updateWireless = (current,_manual,overview) => {
        const selected = document.activeElement;
        patchReadings(list,cardFor(current.filter(item => route.base === 'wifi/' + item.band)));
        patchReadings(tools,bandTools(band,overview?.wifi_bands,current));
        if (selected?.matches('a.setting-row') && !selected.isConnected) {
          const heading = list.querySelector('h2');
          heading.tabIndex = -1; heading.focus({preventScroll:true});
        }
      };
      return choices;
    }
    const row = route.base === 'wifi/shared' ? primary : rows.find(item=>
      route.base.startsWith('wifi/network/') ? item.section === route.base.split('/')[2] : item.band === route.base.split('/')[1]);
    if (!row || (route.base.startsWith('wifi/network/') && route.parent.startsWith('wifi/') && route.parent !== 'wifi/'+row.band)) {
      return errorPage('无线网络','无线配置已变化，请返回无线页面重新选择。');
    }
    const content = wifiForm(row.paired && primary ? primary : row,row.paired ? peer : null,route.id,
      flatBand ? {section:row.section,radio:details.data?.radio} : null);
    const screen = settingsPage(content);
    const band=/^wifi\/([256]g)$/.exec(route.base)?.[1];
    if (flatBand) {
      const controls = radioSettings(details.data.radio,row,band==='6g' ?
        async () => screen.updateWireless?.(await readBand(call)) : null);
      screen.append(controls);
      screen.updateWireless = async (current,manual) => {
        const grouped = activeGroup(current.profiles);
        if (blocksBand(grouped,selectedBand)) {
          screen.replaceChildren(...groupedBandPage(grouped).children);
          screen.updateWireless = null;
          return;
        }
        controls.update(current.radio,current.profiles.find(profile=>profile.section===row.section));
        return content.updateWireless?.(current,manual);
      };
      screen.classList.add('wifi-band-page');
    } else if(band){
      const tools=bandTools(band,data?.wifi_bands,rows);
      const summary=content.querySelector('.wireless-summary');
      if(summary)summary.prepend(tools);else screen.append(tools);
      screen.updateWireless=(current,manual,overview)=>{
        patchReadings(tools,bandTools(band,overview?.wifi_bands,current));
        return content.updateWireless?.(current,manual,overview);
      };
    }else screen.updateWireless = content.updateWireless;
    return screen;
  }
  if (details.error) return errorPage('无线网络',details.error);
  function profileList(current){
    const bands=['2g','5g','6g'].flatMap(band=>{
      const profiles=current.filter(row=>row.band===band);
      if(!profiles.length)return [];
      const names=[...new Set(profiles.map(row=>row.ssid||'未命名网络'))];
      const states=new Set(profiles.map(profileState));
      const state = states.size === 1 ? profileState(profiles[0]) : '状态不同';
      const row = settingRow(bandLabels[band],'#wifi/'+band,'wifi',state,names.join('、'));
      if (modernWireless()) {
        const symbol = row.querySelector('.setting-symbol');
        symbol.classList.add('wifi-band-icon');
        symbol.append(el('span',{class:'wifi-band-badge','aria-hidden':'true'},bandBadges[band]));
      }
      return row;
    });
    const other=current.filter(row=>!['2g','5g','6g'].includes(row.band));
    return card('主网络',...bands,...other.map(row=>profileRow(row)),!current.length?hint('未找到主 Wi-Fi。'):null);
  }
  const networks=profileList(rows);
  const directory=settingsPage(networks,
    card(null,settingRow('扫码连接WiFi','#wifi/scan','qr-code','','查看主网络和访客网络入网二维码')),
    integratedProfile() ? card('多频网络',settingRow('多频设置','#wifi/bands','wifi','','双频合一、三频合一与 MLO')) : null,
    feature('swrt') && writable('wifi') && data?.wifi_bands?.supported ?
      card('多频网络',settingRow('双频合一','#wifi/pairing','wifi',
        data.wifi_bands.known ? (data.wifi_bands.enabled?'已开启':'已关闭') : '未确认','2.4 GHz 与 5 GHz 共用名称和密码')) :
    modernWireless()?null:card('高级管理',settingRow('其他无线设置',luci+'admin/network/wireless','settings','LuCI')),
    card('访客接入',settingRow('访客网络','#wifi/guest','wifi','','单独的名称、密码与隔离策略')));
  directory.updateWireless=current=>patchReadings(networks,profileList(current));
  directory.classList.add('settings-directory','wireless-directory');return directory;
}

function regionSettings(initial, refresh, targetBand="5g") {
  const status = outlet(), message = hint('');
  const choose = select('country',{},'');
  const preview = hint('');
  const submit = button('应用地区',()=>{},{primary:true,submit:true});
  const form = el('form',{class:'settings-form'},field('无线地区',choose),message,preview,
    el('div',{class:'form-buttons'},submit),status);
  const group = card(feature('swrt')?bandLabels[targetBand]+' 无线地区':'无线地区',form);
  let options, radio, saved, working = false;
  const available = () => {
    preview.hidden = choose.value !== 'US' || saved === 'US' || !options?.radios?.some(r=>r.band==='6g' && r.native_regulatory);
    preview.textContent = preview.hidden ? '' : '当前固件的美国地区规则限制 6 GHz 热点主动广播。切换后请核对驱动状态。';
    choose.disabled = working || options?.allowed !== true || !radio || !choose.options.length;
    submit.disabled = choose.disabled || !choose.value ||
      choose.value===saved && options.radios.every(r=>feature('swrt')&&r.band!==targetBand || r.country===saved && (r.band!=='6g' || saved!=='CN' || !r.runtime?.channel))
        && !radio.region_policy_pending;
  };
  group.update = next => {
    const before = choose.value;
    const previous = saved;
    options = next;
    radio = next?.radios?.find(r=>r.band===targetBand && r.native_regulatory);
    saved = radio?.effective_country || radio?.country;
    const entries = (feature('swrt')?radio?.regions:next?.regions) || [];
    const names = typeof Intl.DisplayNames === 'function' ? new Intl.DisplayNames('zh-CN',{type:'region',fallback:'none'}) : null;
    choose.replaceChildren(...entries.map(entry=>el('option',{value:entry.code},
      entry.code+' · '+(entry.code==='00'?'全球默认':entry.code==='CN'?'中国大陆':names?.of(entry.code)||entry.name))));
    choose.value = before && before!==previous ? before : saved || '';
    const mixed = radio && options.radios.some(r=>r.country!==saved);
    message.textContent = !radio ? '暂时无法读取实际无线地区。' : mixed
      ? '同一芯片的频段地区尚未统一。请选择地区后应用。'
      : '此设置适用于所有频段。请按设备实际所在地选择。';
    if(feature('swrt'))message.textContent=entries.length?'仅设置所选无线电，请按实际所在地选择。当前生效地区为 '+saved+'。':'暂时无法核实此无线电的地区和可用选项。';
    const six = next?.radios?.find(r=>r.band==='6g');
    if (radio && !mixed && six) {
      const widths = [...new Set(Object.entries(six.modes || {}).filter(([,ch])=>ch.length)
        .map(([mode])=>/^(?:EHT|HE)(20|40|80|160|320)$/.exec(mode)?.[1]).filter(Boolean))].sort((a,b)=>a-b);
      message.textContent += ' '+(six.reason || (widths.length ? '6 GHz 可选频宽为 '+widths.join(' / ')+' MHz。' : '尚未确认 6 GHz 可用频宽。'));
    }
    available();
  };
  choose.addEventListener('change',available);
  form.addEventListener('submit',event=>{
    event.preventDefault();
    if (submit.disabled) return;
    void apply(submit,status,async()=>{
      const country = choose.value;
      if (!await confirm('应用无线地区',feature('swrt')?'切换地区可能使此频段自动选择信道并短暂断开连接。':country===saved
        ? '将统一所有频段的地区设置。中国大陆地区停用 6 GHz。'
        : '切换地区后，2.4 和 5 GHz 自动选信道，恢复驱动默认功率上限。6 GHz 将暂停，可在支持的地区手动启用。',
        '应用',false,status)) return;
      working=true; available();
      try {
        if (await configure('wifi_radio',{radio:radio.id,country},options.revision,status)) {
          await refresh();
        }
      } finally { working=false; available(); }
    });
  });
  group.update(initial);
  return group;
}

function debugPage(details) {
  if ((!integratedProfile() && !feature('swrt')) || !details?.data)
    return errorPage('调试功能',details.error || '暂时无法读取无线电。');
  const refresh = async () => page.updateDebug(await call('wifi_radios'));
  const regions=(feature('swrt')?['2g','5g'].filter(b=>details.data.radios?.some(r=>r.band===b)):['5g']).map(b=>regionSettings(details.data,refresh,b));
  const power = powerSettings(details.data, refresh);
  const page = settingsPage(...regions, power);
  page.updateDebug = next => { if (next) { regions.forEach(r=>r.update(next)); power.update(next); } };
  return page;
}

function powerSettings(initial, refresh) {
  const band = select('radio',{},'');
  const ceiling = select('txpower',{auto:'驱动默认'},'auto');
  const status = outlet(), observed = hint('');
  const submit = button('应用功率设置',()=>{},{primary:true,submit:true});
  const form = el('form',{class:'settings-form','aria-label':'发射功率'},
    field('频段',band),field('发射功率上限',ceiling),observed,el('div',{class:'form-buttons'},submit),status);
  const group = card('发射功率',form);
  let options, radio, working = false;
  const saved = row => row?.txpower || 'auto';

  function updateAvailability() {
    band.disabled = working || !band.options.length;
    ceiling.disabled = working || options?.allowed !== true || !radio?.interfaces?.length ||
      !radio?.power_choices?.length || radio.effective_country !== radio.country ||
      (radio.band === '6g' && radio.effective_country === 'CN');
    submit.disabled = ceiling.disabled || !ceiling.value || ceiling.value === saved(radio);
  }
  function updatePower(preserveDraft) {
    const previous = radio, draft = ceiling.value;
    radio = options?.radios?.find(r=>r.id === band.value);
    ceiling.replaceChildren(el('option',{value:'auto'},'驱动默认'),
      ...(radio?.power_choices || []).map(value=>el('option',{value:String(value)},value+' dBm')));
    if (![...ceiling.options].some(option=>option.value === saved(radio)))
      ceiling.append(el('option',{value:saved(radio),disabled:true},saved(radio)+' dBm（当前保存值）'));
    ceiling.value = preserveDraft && previous?.id === radio?.id && draft !== saved(previous) &&
      [...ceiling.options].some(option=>option.value === draft && !option.disabled) ? draft : saved(radio);
    observed.textContent = radio?.band === '6g' && radio.effective_country === 'CN' ? '当前地区停用 6 GHz。' :
      Number.isFinite(radio?.current_power) && radio?.power_choices?.length
        ? '驱动读数 '+radio.current_power+' dBm · 当前可设置最高 '+radio.power_choices.at(-1)+' dBm'
        : '频段广播后可读取驱动功率。';
    updateAvailability();
  }
  group.update = next => {
    const selected = band.value;
    options = next;
    const radios = (next?.radios || []).filter(r=>r.native_regulatory && bandLabels[r.band]);
    band.replaceChildren(...radios.map(r=>el('option',{value:r.id},bandLabels[r.band])));
    if (radios.some(r=>r.id === selected)) band.value = selected;
    updatePower(true);
  };
  band.addEventListener('change',()=>{ status.textContent=''; updatePower(false); });
  ceiling.addEventListener('change',updateAvailability);
  form.addEventListener('submit',event=>{
    event.preventDefault();
    if (submit.disabled) return;
    const payload={radio:radio.id,txpower:ceiling.value};
    void apply(submit,status,async ()=>{
      working=true;updateAvailability();
      try {
        if (await configure('wifi_radio',payload,options.revision,status)) {
          await refresh();
        }
      } finally {working=false;updateAvailability();}
    });
  });
  group.update(initial);
  return group;
}

function radioSettings(initial,profile,refreshBand) {
  const status = outlet();
  const device = profile.radio_id;
  let options = initial;
  let radio = options?.radios?.find(r=>r.id===device);
  let working = false;
  const controls = radioControls(radio,()=>!working && options?.allowed===true && (!feature('swrt') || writable('wifi_radio')) && !profile.region_blocked && !profile.repeater_reserved, {
    ehtOnly:()=>profile.mlo_enabled && profile.mlo_bands?.includes(profile.band)
  });
  const confirmRadio = button('应用信道设置',()=>{},{primary:true,submit:true});
  const channelForm=el('form',{class:'settings-form','aria-label':'信道与标准'},controls.fields,
    el('div',{class:'form-buttons'},confirmRadio),status);
  const group=card(null,channelForm);
  const availability=()=>{confirmRadio.disabled=working || !controls.request(radio);};
  group.update=(next,current)=>{
    const previous=radio;
    options=next;
    profile=current||profile;
    radio=options?.radios?.find(r=>r.id===device)||null;
    if (!previous || previous.mode!==radio?.mode || previous.channel!==radio?.channel)
      controls.adopt(controls.initial(radio));
    controls.update(radio);
    availability();
  };
  channelForm.addEventListener('input',availability);
  channelForm.addEventListener('submit',event=>{
    event.preventDefault();
    const payload=controls.request(radio);
    if (confirmRadio.disabled || !payload) return;
    void apply(confirmRadio,status,async()=>{
      working=true;controls.update(radio);availability();
      try {
        if (await configure('wifi_radio',payload,options.revision,status)) {
          if (refreshBand) await refreshBand();
          else {
            const fresh=await call('wifi_radios');
            group.update(fresh);
            const actual=fresh?.radios?.find(r=>r.id===payload.radio);
            if (!actual || actual.mode!==payload.mode || controls.initial(actual).channel!==payload.channel)
              status.textContent='信道设置回读与提交内容不一致，请刷新核对。';
          }
        }
      } finally {working=false;controls.update(radio);availability();}
    });
  });
  group.update(initial);
  return group;
}

function profileState(row) {
  const wait = {DFS:'雷达检测中',ACS:'自动选信道中',COUNTRY_UPDATE:'正在切换地区',HT_SCAN:'信道扫描中'};
  return wait[row.startup] || wirelessState(row.active);
}

function profileRow(row,peer,fromBand){
  const band=row.paired?'2.4 GHz 与 5 GHz':bandLabels[row.band]||row.band;
  const broadcast=peer&&row.broadcast!==peer.broadcast?'分频段广播':row.broadcast===false?'名称已隐藏':'';
  const info=[band,security[row.security]||row.security,broadcast].filter(Boolean).join(' · ');
  const state=peer&&row.active!==peer.active?'频段状态不同':profileState(row);
  const destination = row.paired ? '#wifi/shared' : '#wifi/network/' + row.section;
  const context = fromBand ? '?' + new URLSearchParams({from:fromBand}) : '';
  return settingRow(row.ssid||'未命名网络',destination+context,'wifi',state,info);
}

function bandGroupPage(initial) {
  let {profiles: rows,radio: radios} = initial;
  let working = false, reloadAfterSave, groupNameEdited = false, mloNameEdited = false;
  const primary = () => rows.find(row=>row.band === '2g') || rows[0];
  const bandProfile = band => rows.find(row=>row.band === band);
  const canGroup = band => {
    const row = bandProfile(band);
    return row?.enabled === true && !row.region_blocked && !row.repeater_reserved;
  };

  const mode = select('band_group',{split:'各频段独立',dual:'双频合一 · 2.4 / 5 GHz',tri:'三频合一 · 2.4 / 5 / 6 GHz'},'split');
  const ssid = el('input',{name:'ssid',maxLength:32});
  const encryption = select('security',{none:'开放',owe:'增强开放（OWE）',psk2:'WPA2','sae-mixed':'WPA2 / WPA3',sae:'WPA3'},'none');
  const key = el('input',{type:'password',name:'key',autocomplete:'new-password'});
  const keyRow = field('密码',passwordField(key,'显示或隐藏密码'));
  const shared = formSection('共享网络',null,field('Wi-Fi 名称',ssid),field('加密方式',encryption),keyRow);
  const sharedState = hint(''), sharedStatus = outlet();
  const selectionFor = mode => mode === 'tri' ? allBands : mode === 'dual' ? allBands.slice(0,2) : [];
  const currentRadio = band => radios?.radios?.find(radio=>radio.id === bandProfile(band)?.radio_id);
  function bandEditors(title, onlyEht) {
    const fields = el('div',{class:'stack'});
    const section = el('details',{class:'advanced-fields'},
      el('summary',{},title),fields);
    const editors = new Map(allBands.map(band=>{
      const radio = currentRadio(band);
      const controls = radioControls(radio,()=>radios?.allowed===true && !working && !reloadAfterSave,{
        title:bandLabels[band],ehtOnly:()=>onlyEht(band)
      });
      fields.append(controls.fields);
      return [band,{radio,controls}];
    }));
    return {section, update(selection, reset=false) {
      section.hidden = !selection.length;
      for (const [band,entry] of editors) {
        const radio = currentRadio(band);
        const {controls} = entry;
        if (reset || entry.radio?.mode!==radio?.mode || entry.radio?.channel!==radio?.channel) controls.adopt(controls.initial(radio));
        entry.radio = radio;
        controls.fields.hidden = !selection.includes(band);
        controls.update(radio,false,selection.includes(band) && onlyEht(band));
      }
    }, requests(selection) {
      return selection.map(band=>editors.get(band).controls.request(currentRadio(band))).filter(request=>request!==undefined);
    }};
  }
  const groupEditors = bandEditors('各频段射频设置',band=>Boolean(primary()?.mlo_enabled && primary()?.mlo_bands?.includes(band)));
  const linkEditors = bandEditors('各链路射频设置',()=>true);
  const applyGroup = button('应用合一设置',()=>{},{primary:true,submit:true});
  const groupForm = el('form',{class:'settings-form'},field('主网络模式',mode),shared,sharedState,groupEditors.section,
    el('div',{class:'form-buttons'},applyGroup),sharedStatus);

  const choices = {'2g-5g':'2.4 + 5 GHz','2g-6g':'2.4 + 6 GHz','5g-6g':'5 + 6 GHz','2g-5g-6g':'2.4 + 5 + 6 GHz'};
  const bands = select('mlo_bands',choices,'2g-5g');
  const mloSsid = el('input',{name:'mlo_ssid',maxLength:32});
  const mloKey = el('input',{type:'password',name:'mlo_key',autocomplete:'new-password'});
  const mloKeyRow = field('WPA3 密码',passwordField(mloKey,'显示或隐藏密码'));
  const mloToggle = select('mlo_enabled',{on:'启用',off:'关闭'},'off');
  const mloFields = formSection('多链路网络',null,field('链路频段',bands),field('Wi-Fi 名称',mloSsid),mloKeyRow);
  const mloState = hint(''), mloStatus = outlet(), observed = el('div',{role:'status'});
  const applyMlo = button('应用 MLO 设置',()=>{},{primary:true,submit:true});
  const mloForm = el('form',{class:'settings-form'},field('MLO',mloToggle),mloFields,mloState,linkEditors.section,
    el('div',{class:'form-buttons'},applyMlo),mloStatus);

  function bandReason(band) {
    const matches = rows.filter(row=>row.band === band);
    if (matches.length !== 1) return '无法唯一匹配主网络';
    const reason = matches[0].mlo_unavailable || '';
    if (reason === '请将该频段设为 Wi-Fi 7' && radios?.allowed === true &&
        Object.keys(currentRadio(band)?.modes || {}).some(mode=>mode.startsWith('EHT'))) return '';
    return reason;
  }
  function syncSuggestedNames() {
    const current = primary();
    if (!groupNameEdited)
      ssid.value = current?.band_group && current.ssid ? current.ssid : suggestedSsid(rows);
    if (!mloNameEdited) {
      const used = new Set(rows.map(row => row.ssid));
      if (mode.value !== 'split' && ssid.value) used.add(ssid.value);
      mloSsid.value = current?.mlo_ssid || suggestedSsid(rows,used);
    }
  }
  function loadGroup() {
    groupNameEdited = false;
    mode.value = primary()?.band_group || 'split';
    encryption.value = Object.hasOwn({none:1,owe:1,psk2:1,'sae-mixed':1,sae:1},primary()?.security) ? primary().security : 'none';
    key.value = '';
  }
  function loadMlo() {
    mloToggle.value = primary()?.mlo_enabled ? 'on' : 'off';
    const selection = ['2g','5g','6g'].filter(band=>primary()?.mlo_bands?.includes(band)).join('-');
    bands.value = Object.hasOwn(choices,selection) ? selection : '2g-5g';
    mloNameEdited = false;
    mloKey.value = '';
  }
  function update() {
    syncSuggestedNames();
    const current = primary(), split = mode.value === 'split', tri = mode.value === 'tri';
    const groupBands = selectionFor(mode.value);
    const blocked = !split && groupBands.filter(band=>!canGroup(band));
    for (const option of mode.options) {
      if (option.value === 'split') continue;
      const needed = option.value === 'tri' ? ['2g','5g','6g'] : ['2g','5g'];
      option.disabled = option.value !== (current?.band_group || 'split') && !needed.every(canGroup);
    }
    mode.disabled = working;
    shared.hidden = split;
    ssid.disabled = encryption.disabled = split || working;
    ssid.required = !split;
    for (const option of encryption.options) option.disabled = tri && option.value !== 'sae';
    if (tri) encryption.value = 'sae';
    const passwordless = ['none','owe'].includes(encryption.value);
    keyRow.hidden = passwordless;
    key.disabled = split || passwordless || working;
    key.required = !key.disabled && (!current?.band_group || encryption.value !== current.security);
    key.placeholder = key.required ? '8 至 63 字节' :
      current?.has_key ? '已设置密码，留空沿用' : '留空沿用当前密码';
    sharedState.textContent = blocked?.length
      ? '请先启用这些主网络并退出中继占用 · '+blocked.map(band=>bandLabels[band]).join('、')
      : split && current?.band_group ? '应用后恢复合并前各频段的设置。'
      : !split ? '所选频段共用 Wi-Fi 名称与加密设置。' : '';
    groupEditors.update(groupBands);
    applyGroup.disabled = working || Boolean(reloadAfterSave) || Boolean(blocked?.length)
      || split && !current?.band_group || groupEditors.requests(groupBands).includes(null);

    const mloOn = mloToggle.value === 'on';
    const ready = Object.keys(choices).some(key=>key.split('-').every(band=>!bandReason(band)));
    const selection = bands.value.split('-');
    const unavailable = selection.flatMap(band=>bandReason(band) ? [bandLabels[band]+' '+bandReason(band)] : []);
    for (const option of bands.options)
      option.disabled = option.value.split('-').some(band=>bandReason(band));
    if (mloOn && !current?.mlo_enabled && unavailable.length && ready) {
      bands.value = [...bands.options].find(option=>!option.disabled).value;
      return update();
    }
    mloToggle.disabled = working;
    mloToggle.options[0].disabled = !ready && !current?.mlo_enabled;
    mloFields.hidden = !mloOn;
    bands.disabled = mloSsid.disabled = mloKey.disabled = !mloOn || working;
    mloSsid.required = mloOn;
    mloKey.required = mloOn && !current?.mlo_has_key;
    mloKey.placeholder = current?.mlo_has_key ? '留空沿用当前密码' : '8 至 63 字节';
    mloState.textContent = mloOn && unavailable.length ? unavailable.join(' · ') : !ready
      ? rows.filter(row=>row.mlo_unavailable).map(row=>bandLabels[row.band]+' '+row.mlo_unavailable).join(' · ')
      : '使用所选的 Wi-Fi 7 频段建立独立的 WPA3 网络。';
    linkEditors.update(mloOn ? selection : []);
    applyMlo.disabled = working || Boolean(reloadAfterSave)
      || (mloOn ? !ready || unavailable.length > 0 || linkEditors.requests(selection).includes(null) : !current?.mlo_enabled);
    const liveLinks = current?.mlo_links || [];
    const live = liveLinks.filter(link=>link.active).length;
    const summary = !current?.mlo_enabled ? '已关闭' : live === liveLinks.length && live >= 2
      ? live+' 条链路运行中' : live+' / '+liveLinks.length+' 条链路已启动';
    observed.replaceChildren(statusList([['运行状态',summary],...liveLinks.map(link=>[
      bandLabels[link.band],link.active ? link.frequencyMHz+' MHz · 广播中'
        : link.state === 'DFS' ? '正在检测雷达' : link.state === 'ACS' ? '正在选信道' : '等待链路就绪'
    ])]));
  }
  const reloadStatus = outlet();
  const reload = button('重新读取 Wi-Fi 状态',async ()=>{
    try { page.updateWireless(await readBand(call)); } catch (error) {
      reloadStatus.textContent = error.message;
    }
  },{icon:'refresh-cw'});
  const reread = el('div',{class:'actions',hidden:true},reload,reloadStatus);
  const page = settingsPage(card('双频与三频合一',groupForm),
    primary()?.mlo_configurable ? card('Wi-Fi 7 MLO',mloForm,observed)
      : card('Wi-Fi 7 MLO',hint('当前无线驱动未开放 MLO 配置。')),reread);
  page.updateWireless = next => {
    if (!Array.isArray(next?.profiles) || !next.profiles.length) return false;
    rows = next.profiles;
    radios = next.radio || (radios?.profile_revision === rows[0].config_revision ? radios : null);
    if (reloadAfterSave) {
      reloadAfterSave();
      reloadAfterSave = undefined;
      groupEditors.update([],true);
      linkEditors.update([],true);
      reread.hidden = true;
    }
    update();
  };
  async function submit(button,status,payload,load,title,description) {
    if (button.disabled) return;
    await apply(button,status,async()=>{
      if (!await confirm(title,description,'应用',false,status)) return;
      working=true;update();
      try {
        if (await configure('wifi',payload,primary()?.config_revision,status)) {
          reloadAfterSave = load;
          try {
            const verify = fresh => {
              if (!Array.isArray(fresh?.profiles) || !fresh.profiles.length) return false;
              if (payload.band_group==='split') return !activeGroup(fresh.profiles) &&
                rows.filter(row=>row.band_group || row.paired).every(old=>fresh.profiles.some(row=>
                  row.section===old.section && row.band===old.band && !row.paired));
              if (!payload.band_group) return true;
              return selectionFor(payload.band_group).every(band=>fresh.profiles.some(row=>
                row.band===band && row.band_group===payload.band_group && row.ssid===payload.ssid &&
                row.security===payload.security && (['none','owe'].includes(row.security) ||
                row.has_key===true || (!Object.hasOwn(row,'has_key') && !payload.key))));
            };
            let tries=0;
            const fresh=await reconnect(()=>readBand(call),{accept:value=>verify(value)||++tries>=3});
            if (!verify(fresh)) {
              status.textContent='尚未确认所有频段的配置和加密状态，请重新读取设置后核对。';
              reread.hidden=false;
              return;
            }
            if (page.updateWireless(fresh) === false) throw new Error();
          } catch {
            if (reloadAfterSave) {
              reloadStatus.textContent = '设置已写入，正在等待最新无线读数。';
              reread.hidden = false;
            }
          }
        }
      } finally {working=false;update();}
    });
  }
  groupForm.dataset.operation = mloForm.dataset.operation = 'wifi';
  groupForm.refreshAvailability = mloForm.refreshAvailability = update;
  ssid.addEventListener('input',()=> { groupNameEdited = true; });
  mloSsid.addEventListener('input',()=> { mloNameEdited = true; });
  // A new group must not inherit an open primary network silently.
  mode.addEventListener('change',()=>{
    if (mode.value==='dual' && !activeGroup(rows) && ['none','owe'].includes(encryption.value))
      encryption.value='sae-mixed';
    update();
  });
  encryption.addEventListener('change',update);
  groupForm.addEventListener('input',update);
  mloForm.addEventListener('input',update);
  groupForm.addEventListener('submit',event=>{
    event.preventDefault();
    const open = ['none','owe'].includes(encryption.value);
    if (mode.value !== 'split' && !open) {
      const errors = wifiInputErrors({ssid:ssid.value,key:key.value,security:encryption.value,
        previousSecurity:activeGroup(rows) && primary()?.security});
      if (errors.key || errors.ssid) { sharedStatus.textContent=errors.key || errors.ssid; return; }
    }
    const payload = mode.value === 'split' ? {band_group:'split'} :
      {band_group:mode.value,ssid:ssid.value,security:encryption.value,key:open?'':key.value};
    const requests = groupEditors.requests(selectionFor(mode.value));
    if (requests.length) payload.radios = requests;
    void submit(applyGroup,sharedStatus,payload,loadGroup,'应用多频合一',open && mode.value!=='split' ? '所选网络将允许无需密码连接。确认继续？' : '主网络将按所选模式广播，无线连接可能短暂中断。');
  });
  mloForm.addEventListener('submit',event=>{
    event.preventDefault();
    const payload = mloToggle.value === 'on'
      ? {mlo_enabled:true,mlo_bands:bands.value,mlo_ssid:mloSsid.value,mlo_key:mloKey.value}
      : {mlo_enabled:false};
    const requests = mloToggle.value === 'on' ? linkEditors.requests(bands.value.split('-')) : [];
    if (requests.length) payload.radios = requests;
    void submit(applyMlo,mloStatus,payload,loadMlo,'应用 MLO 设置','链路频宽和信道与同频段的主网共享，无线连接可能短暂中断。');
  });
  loadGroup(); loadMlo(); update();
  return page;
}

function wifiUnify(mode, rows) {
  const status = outlet();
  let active=false, factoryName='';
  const toggle = button('双频合一',()=>apply(toggle,status,async () => {
    const enabled = !active;
    const prepared = await runPanel('host_prepare',{enabled});
    const detail = enabled ? pairingDescription(false) : '';
    if (!await confirm(enabled ? '开启双频合一' : '关闭双频合一',[detail,prepared.warning || '无线连接可能短暂中断。'].filter(Boolean).join(' '),'应用',false,status)) {
      status.textContent = '已取消。'; return;
    }
    let acknowledged = false, configured = null;
    try {
      await runPanel('host_execute',{enabled,revision:prepared.revision,confirmation:prepared.confirmation});
      acknowledged = true;
    } catch(error) {
      if (!['offline','rpc','unavailable','panel_timeout'].includes(error.code)) throw error;
    }
    status.textContent = '正在核实 2.4 GHz 与 5 GHz 的无线状态…';
    const result = await reconnect(async()=>{
      const state = await panelRead('wifi_pairing_status');
      configured = state?.configured ?? null;
      return state;
    },{accept:state=>state?.configured===enabled&&state?.running===true});
    const message = result ? (acknowledged?'已应用，两个频段的无线状态已核实。':'两个频段当前的无线状态与设置一致。')
      : configured === enabled ? '设置已写入，但尚未核实两个频段的无线状态。' : '应用结果尚未确认，请重新连接后查看当前状态。';
    status.textContent = message;
    if (typeof configured === 'boolean') {
      active = configured;
      toggle.setAttribute('aria-checked',String(active));
      description.textContent = pairingDescription(active);
    }
  }));
  toggle.className = 'ios-switch';
  toggle.setAttribute('role','switch');
  toggle.setAttribute('aria-label','双频合一');
  toggle.replaceChildren(el('span',{class:'switch-track','aria-hidden':'true'},el('span')));
  const description=hint(''),label=el('div',{class:'switch-copy',onclick:()=>toggle.click()},el('strong',{},'双频合一'),description);
  const pairingDescription=enabled=>enabled?'两个频段共用名称与密码':factoryName?'开启后，两个频段共用名称 '+factoryName+' 和 2.4 GHz 的密码及加密方式。':'开启后，两个频段使用 2.4 GHz 的名称与密码。';
  const profiles=statusList([]);
  const section=card('主网频段',el('div',{class:'switch-row','data-operation':'wireless'},label,toggle),profiles,status);
  section.update=(mode,rows)=>{
    const bands=['2g','5g'].map(band=>rows.filter(r=>r.band===band));
    const base=bands[0][0]?.ssid?.match(/^(Sios-.+)-2\.4G$/)?.[1];
    factoryName=base && bands[1][0]?.ssid===base+'-5G'?base:'';
    const ready=!!mode?.supported&&mode.known&&bands.every(b=>b.length===1&&b[0].enabled&&b[0].editable);
    active=mode?.known&&typeof mode.enabled==='boolean'?mode.enabled:ready&&rows.some(row=>row.paired);
    toggle.disabled=!ready||toggle.hasAttribute('data-pending');toggle.setAttribute('aria-checked',String(active));
    description.textContent=!mode?.supported?'此设备不支持双频合一':!ready?'当前无线配置暂不可切换':pairingDescription(active);
    patchReadings(profiles,statusList(bands.map((band,i)=>[i?'5 GHz':'2.4 GHz',band.map(r=>r.ssid).filter(Boolean).join('、')||'未报告'])));
  };section.update(mode,rows);return section;
}

function wifiForm(row, peer, source, bandEditor) {
  const isShared = !!peer;
  const chosen = (primary, other) => bandEditor && other && other.section === bandEditor.section ? other : primary;
  const selected = chosen(row,peer);
  const cannotStart = profile => {
    if (!bandEditor || profile.band!=='6g' || profile.enabled) return false;
    const r=bandEditor.radio?.radios?.find(r=>r.id===profile.radio_id);
    return !r?.modes?.[r.mode]?.includes(r.channel==='0'?'auto':r.channel);
  };
  const allowPower = profile => (!feature('swrt') || writable('wifi_power')) && !cannotStart(profile) && typeof profile.profile_enabled === 'boolean' && (profile.radio_enabled === true || profile.radio_can_start) && !profile.region_blocked && !profile.repeater_reserved;
  const power = bandEditor ? select('enabled',{true:'启用',false:'停用'},String(selected.enabled===true)) : null;
  const read = () => bandEditor ? readBand(call) : call('wireless');
  const powerRow = power ? field('启用 Wi-Fi',power) : null;
  function updatePower(profile) {
    if (!power) return;
    power.disabled = !allowPower(profile);
    if (cannotStart(profile)) power.value='false';
  }
  updatePower(selected);
  const configRevision=getSnapshot()?.config_revision;
  const heading = peer ? '2.4 GHz 与 5 GHz' : bandLabels[row.band] || '无线网络';
  const sourceBand=/^wifi\/([256]g)$/.exec(source)?.[1];
  const runtimeView = (a,b) => el('div',{class:'wireless-observations'},[a,b].filter(r=>r&&(!sourceBand||r.band===sourceBand)).map(r=>{
    const band=bandLabels[r.band]||'无线网络',caption='配置信道 · '+(r.channel==='auto'?'自动':labelValue(r.channel));
    return !sourceBand&&typeof r.radio_id==='string'&&/^[A-Za-z0-9_]{1,64}$/.test(r.radio_id)
      ?settingRow(band+' 信道与带宽','#wifi/radio/'+r.radio_id+'?'+new URLSearchParams({from:source}),null,wirelessState(r.active),caption)
      :el('div',{},el('div',{},el('strong',{},band),el('span',{class:r.active===true?'tag good':'tag'},wirelessState(r.active))),el('small',{},caption));
  }));
  const runtime = runtimeView(row,peer);
  runtime.id = 'wifi-runtime';
  const sixGHz = row.band === '6g';
  const oweSix = sixGHz && integratedProfile();
  const validSix = mode => mode === 'sae' || oweSix && mode === 'owe';
  if (!row.editable || (sixGHz && !validSix(row.security))) {
    return card(row.ssid||heading,runtime,
      settingRow('高级无线设置',regionUrl,'settings','LuCI','在这里管理当前加密方式'));
  }
  const ssid = el('input',{name:'ssid',value:row.ssid,required:true,maxlength:32,'aria-describedby':'ssid-guidance',autocapitalize:'off',spellcheck:false});
  const owe = '增强开放（OWE）';
  const availableSecurity = row.owe_supported ? {none:security.none,owe,...security} : security;
  const type = oweSix ? select('security',{owe,sae:'WPA3'},row.security) : sixGHz ? el('input',{type:'hidden',value:row.security}) : select('security',availableSecurity,row.security);
  const securityHelp={none:'连接时无需密码',owe:'连接时无需密码，支持的设备会加密无线流量',psk2:'适合需要 WPA2 的旧设备',sae:'仅允许支持 WPA3 的设备','sae-mixed':'允许 WPA2 与 WPA3 设备同时连接'};
  for(const option of type.options || [])option.dataset.description=securityHelp[option.value];
  const securityFields = sixGHz && !oweSix ? [type,statusList([['加密方式','WPA3 个人版']])] : field('加密',type);
  const key = el('input',{name:'key',type:'password',placeholder:'留空沿用原密码',autocomplete:'new-password',maxlength:63,
    'aria-label':'无线密码','aria-describedby':'key-guidance'});
  const secretField=passwordField(key,'显示或隐藏密码');
  const fieldKey = field('无线密码',secretField);
  const nameHelp = el('p',{class:'field-guidance',id:'ssid-guidance'});
  const keyHelp = el('p',{class:'field-guidance',id:'key-guidance'});
  const status = outlet();
  const visibility=[['broadcast',row],['peer_broadcast',peer]].filter(([,r])=>typeof r?.broadcast==='boolean').map(([name,r])=>{
    const control=select(name,{true:'广播',false:'隐藏'},String(r.broadcast));
    return {name,control,label:field(peer?(bandLabels[r.band]||r.band)+' 广播名称':'广播网络名称',control)};
  });
  const initial=(a,b)=>({ssid:a.ssid,security:a.security,key:'',
    ...(bandEditor ? {enabled:String(chosen(a,b).enabled===true)} : {}),...Object.fromEntries(visibility.map(v=>[v.name,String((v.name==='broadcast'?a:b).broadcast)]))});
  let conflict = false, unavailable = false;
  const submit = button('应用',()=>{}, {primary:true,submit:true});
  const review = button('核对最新配置',()=>apply(review,status,async()=>{
    await updateWireless(await read(),true);
  }));
  review.hidden = true;
  const form = el('form',{class:'settings-form'},powerRow,row.band_group ? settingRow('共享名称与密码','#wifi/bands','wifi','','在多频设置中修改') : null,formSection('网络名称',isShared?'名称和密码由两个频段共用。':null,field('Wi-Fi 名称',ssid),nameHelp,...visibility.map(v=>v.label)),
    formSection('安全',sixGHz ? null : 'WPA3 需要终端支持；混合模式兼容较早的设备。',securityFields,fieldKey,keyHelp),
    selected.region_blocked?hint('中国大陆地区停用 6 GHz。'):null,el('div',{class:'form-buttons'},submit,review),status);
  function validate() {
    ssid.disabled = type.disabled = Boolean(row.band_group);
    const passwordless = ['none','owe'].includes(type.value);
    fieldKey.hidden = keyHelp.hidden = passwordless;
    if (bandEditor) {
      key.disabled = passwordless || Boolean(row.band_group);
      secretField.querySelector('button').disabled = key.disabled;
    }
    const required = !passwordless && type.value !== row.security;
    key.required = required;
    key.placeholder = passwordless ? '此加密方式无需密码' : required ? '请输入新加密方式的密码' : '留空沿用原密码';
    const errors = wifiInputErrors({ssid:ssid.value,key:key.value,security:type.value,previousSecurity:row.security});
    if (row.mlo_enabled && ssid.value === row.mlo_ssid)
      errors.ssid = '此名称已用于 MLO，请为主网络填写不同的名称。';
    ssid.setCustomValidity(errors.ssid);
    key.setCustomValidity(errors.key);
    nameHelp.textContent = errors.ssid || `${new TextEncoder().encode(ssid.value).length} / 32 字节`;
    keyHelp.textContent = passwordless ? '' : errors.key || (required ? '更换加密方式需要重新设置 8 至 63 字节密码。' : '留空沿用设备密码；新密码为 8 至 63 字节。');
    nameHelp.classList.toggle('error',!!errors.ssid);
    keyHelp.classList.toggle('error',!!errors.key);
    ssid.setAttribute('aria-invalid',String(!!errors.ssid));
    key.setAttribute('aria-invalid',String(!!errors.key));
    form.refreshAvailability?.();
  }
  const formRevision=(a,b)=>[a.revision,b?.revision||'',a.config_revision||''].join(':');
  editableDraft(form,status,'wifi:'+row.section+':'+(peer?.section || '')+(bandEditor?':'+bandEditor.section:''),formRevision(row,peer),async()=>{
    conflict = false;review.hidden = true;
    await updateWireless(await read());validate();
  });
  form.dataset.operation = 'wireless';
  form.refreshAvailability = () => { submit.disabled = conflict || unavailable; };
  conflict = hasDraftConflict(form);review.hidden = !conflict;form.refreshAvailability();
  form.addEventListener('input',validate);
  type.addEventListener('change',validate);
  validate();
  async function updateWireless(data,manual = false) {
    const rows = (bandEditor ? data?.profiles : data) || [];
    const next = rows.find(item=>item.section === row.section);
    const other = peer ? rows.find(item=>item.section === peer.section) : null;
    if (!next || next.band !== row.band || (sixGHz && !validSix(next.security)) || peer && (!other||!other.paired||!other.editable) || !!next.paired !== !!row.paired || next.editable !== true || typeof next.broadcast!==typeof row.broadcast || typeof other?.broadcast!==typeof peer?.broadcast) {
      unavailable = true; form.refreshAvailability();
      status.textContent = '无线网络结构或编辑权限已变化，请返回无线列表重新选择；草稿仍保留。';
      return false;
    }
    if (bandEditor) bandEditor.radio = data.radio;
    const profile = chosen(next,other);
    const fresh = runtimeView(next,other);fresh.id = runtime.id;
    patchReadings(runtime,fresh);
    if (!conflict && next.revision === row.revision && other?.revision === peer?.revision && next.config_revision===row.config_revision) {
      row=next;peer=other;
      updatePower(profile);
      form.refreshAvailability();
      return true;
    }
    if (hasFormDraft(form)) {
      conflict = true; review.hidden = false; form.refreshAvailability();
      status.textContent = '设备配置已有变化，草稿已保留。请核对最新配置后保存。';
      if (!manual || !await confirm('核对无线配置',
        '设备名称：'+next.ssid+'；加密：'+(security[next.security] || next.security)+'。已编辑的内容将保留，未编辑的字段更新为设备配置。',
        '保留修改并继续',false,status)) return false;
    }
    rebaseDraft(form,initial(next,other),formRevision(next,other));
    row = next;peer = other;updatePower(profile);
    conflict = false; review.hidden = true; form.refreshAvailability();validate();
    status.textContent = hasFormDraft(form) ? '已核对设备配置，未保存的修改已保留。' : '已读取设备最新配置。';
    return true;
  }
  form.addEventListener('submit', async event => {
    event.preventDefault();
    validate();
    if (!form.reportValidity() || conflict || unavailable) return;
    apply(submit,status,async()=>{
      const submitted={section:row.section,ssid:ssid.value,security:type.value,key:fieldKey.hidden?'':key.value,revision:row.revision,peer_revision:peer?.revision||''};
      if (bandEditor) {
        if (!power.disabled && (power.value === 'true') !== chosen(row,peer).enabled) submitted.enabled = power.value === 'true';
        if ('enabled' in submitted) submitted.power_section = bandEditor.section;
        power.disabled = true;
      }
      for(const v of visibility){submitted[v.name]=v.control.value==='true';v.control.disabled=true;}
      ssid.disabled=type.disabled=key.disabled=true;
      try {
        // The host adapter exposes power as its own revision-checked transaction.
        const powerOnly=feature('swrt') && 'enabled' in submitted;
        if(powerOnly && (submitted.ssid!==row.ssid || submitted.security!==row.security || submitted.key ||
            visibility.some(v=>submitted[v.name] !== (v.name==='broadcast'?row:peer).broadcast))){
          status.textContent='请分别应用 Wi-Fi 启停和网络设置。';
          return;
        }
        const payload=powerOnly ? {section:submitted.power_section,enabled:submitted.enabled} : submitted;
        let revision=row.config_revision||configRevision;
        if (powerOnly) {
          // wifi_power versions only wireless. The normal editor versions all network packages.
          const snapshot=await call('wifi_power');
          const target=chosen(row,peer);
          const current=snapshot?.profiles?.find(p=>p.section===target.section);
          if (snapshot?.allowed!==true || !current || !current.config_revision ||
              current.band!==target.band || current.radio_id!==target.radio_id ||
              current.revision!==target.revision || current.enabled!==target.enabled || !allowPower(current)) {
            status.textContent='无线配置或权限已变化，请刷新后再操作。';
            return;
          }
          revision=current.config_revision;
        }
        if(await configure(powerOnly?'wifi_power':'wifi',payload,revision,status)) {
          const profilesOf = result => bandEditor ? result?.profiles : result;
          const matches = rows => {
            if (!Array.isArray(rows)) return false;
            const next = rows.find(v=>v.section===row.section);
            const other = peer ? rows.find(v=>v.section===peer.section) : null;
            if (!next || next.band!==row.band || !!next.paired!==!!row.paired ||
                (next.band_group||'')!==(row.band_group||'') ||
                next.ssid!==submitted.ssid || next.security!==submitted.security ||
                peer && (!other?.paired || other.band!==peer.band ||
                  other.ssid!==submitted.ssid || other.security!==submitted.security)) return false;
            return visibility.every(v=>(v.name==='broadcast'?next:other)?.broadcast===submitted[v.name]) &&
              (!('enabled' in submitted) || chosen(next,other)?.enabled===submitted.enabled);
          };
          // A wireless reload can return the preceding snapshot. Retry reads only.
          let stale = 0;
          const fresh = await reconnect(read,{
            accept:result=>powerOnly || matches(profilesOf(result)) || ++stale >= 3,
            waiting:()=>{status.textContent='等待重新读取无线状态；不会重复提交。';}
          });
          if(!fresh){status.textContent='配置已写入，运行状态暂不可用，请恢复连接后检查。';return;}
          const rows = bandEditor ? fresh.profiles : fresh;
          const next=rows.find(v=>v.section===row.section),other=peer?rows.find(v=>v.section===peer.section):null;
          if (bandEditor) bandEditor.radio = fresh.radio;
          const profile = chosen(next,other);
          if (powerOnly) {
            const actual=rows.find(p=>p.section===payload.section);
            if (!actual || actual.enabled!==payload.enabled || actual.profile_enabled!==payload.enabled) {
              unavailable=true; form.refreshAvailability();
              status.textContent='启停状态未能核实，请刷新后检查。';
              return;
            }
            if (!!next?.paired!==!!row.paired) {
              acceptDraft(form,formRevision(actual,null));
              if (form.isConnected) location.hash='#wifi';
              return;
            }
          }
          if(!next||peer&&!other||(!powerOnly && !matches(rows))||!!next.paired!==!!row.paired||next.ssid!==submitted.ssid||next.security!==submitted.security||peer&&(other.ssid!==submitted.ssid||other.security!==submitted.security)||visibility.some(v=>(v.name==='broadcast'?next:other)?.broadcast!==submitted[v.name])
            || 'enabled' in submitted && profile.enabled !== submitted.enabled){
            unavailable=true;form.refreshAvailability();status.textContent='配置回读与提交内容不一致。请返回无线列表核对。';return;
          }
          row=next;peer=other;
          if (power) power.value=String(profile.enabled===true);
          if (bandEditor) patchReadings(runtime,runtimeView(next,other));
          key.value='';secretField.hide();acceptDraft(form,formRevision(row,peer));validate();
          status.textContent='已读回无线配置。';
        }
      } finally {
        ssid.disabled=type.disabled=key.disabled=false;
        for (const v of visibility) v.control.disabled=false;
        updatePower(chosen(row,peer));validate();
      }
    });
  });
  const summary=el('div',{class:'wireless-summary'},card('运行信息',runtime));
  const content = bandEditor || feature('swrt')
    ? el('div',{class:'stack wifi-band-settings'},card(null,form),bandEditor ? null : card('信道与带宽',runtime))
    : el('div',{class:'wireless-layout'},card('网络设置',form),summary);
  content.updateWireless = updateWireless;
  return content;
}


return {page:wifi,debugPage};
}

