import {supports} from './api.js';
import {signalBars} from './signal-bars.js';
import {createNotificationSystem} from './notifications.js';
import {hardwarePage,rebootSchedulePage} from './hardware.js';
import {qosPage} from './hnat-qos.js';
import {flowAccelerationPage} from './flow-acceleration.js';
import {mobileNetworkPage} from './mobile-network.js';
import {modemPage} from './cellular-modem.js';
import { el, icon, brandLogo, button, link, card, iconButton, statusList, badge, hint, pageMessage, settingRow, settingsPage, openTool, select, field, formSection, passwordField } from './ui.js';
import { panelRead, panelControl, panelJob, bandLockOperation, cellLockOperation, cellLockFields, cellLockBands, numericCellBand, unlockOperations } from './panel.js';
import {cellularSignal,carrierStatusLabels,lockRetention} from './cellular-signal.js';
import {quotaPage} from './cellular-quota.js';
import {networkLabel} from './network-label.js';
import { attachGlass } from './glass.js';
import { destinations as pages,routeInfo, parentScreens, returnDestination, navTab, pageOffset } from './navigation.js';
import { trafficComponents, usageTotals, TRAFFIC_SAMPLE_MS } from './traffic.js';
import { surfaceMotion, foldMotion, enhanceDisclosures, viewMotion, stopViewMotion, leaveView, chartPathMotion, reducedMotion } from './motion.js';
import { call, clearSession, hasSession, login, logout, onSessionExpired } from './api.js';
import {accountPage,guidePage} from './first-use.js';
import { integratedProfile, managementName, managementUrl, bytes, carrierAggregation, carrierBandwidthLabel, carrierGroupLabel, clientKind, connectionStatus, labelValue, portMatches, servingRadio, temperatureReading, topology, uplinkSummary, uptime } from './display.js';
import { patchReadings, rollingReading, readingMeter } from './readings.js';
import {topologyPanel} from './topology.js';
import {visible as routeVisible, feature, writable, setFeatures} from './features.js';
import {homeNeighbors, findNeighbor, neighborKey, cellBandLabel} from './home-neighbors.js';
import { retainDraft, acceptDraft, hasDrafts, hasFormDraft, hasDraftConflict, discardDraft, rebaseDraft, clearDrafts } from './drafts.js';
import { reconnect } from './recovery.js';
import {configuration} from './configuration.js';
import {clearOperationNotices,operationNotice} from './operation-notice.js';
import {routerPages} from './router-pages.js';
import {smsPage} from './sms.js?v=1.1.6.14';
import {enhanceControls,closePicker} from './controls.js';
import {directorySearch} from './settings-search.js';
import {devicePages} from './devices.js';
import {clientMac} from './client-address.js';
import {systemPages} from './system-pages.js';
import {backupPage} from './maintenance.js';
import {diagnosticsPage} from './diagnostics.js';
import {wirelessPages,readsRadioDetails,readBand} from './wireless-pages.js';
import {closeWifiShare} from './wifi-share.js';
import {wiredPages} from './wired-pages.js';
import {softwarePage, packageRead, pluginDirectory, pluginPage, pluginServicesPage} from './system-software.js';

const app = document.querySelector('#app');
enhanceDisclosures(app);
const directoryQueries=new Map();
const notice = document.querySelector('#notice');
const root = document.documentElement;
const luci = managementUrl(location,true);
const build = () => integratedProfile()
  ? snapshot?.board?.release?.version || '—'
  : new URL(import.meta.url).searchParams.get('v') || 'development';
const themes = {system:'跟随系统',light:'浅色',dark:'深色'};
const themeIcons = {system:'sun-moon',light:'sun',dark:'moon'};
const portModes = {wan:'固定 WAN',lan:'固定 LAN',auto:'WAN/LAN 自适应'};
const security = {none:'开放网络',psk2:'WPA2',sae:'WPA3','sae-mixed':'WPA2 / WPA3'};
let snapshot = null;
let pageKey = '';
let timer = 0;
let busy = 0;
let generation = 0;
let activeView;
let pageHeading;
let pageConnection;
let connectionDetails;
let mobileHeading;
let layout;
let detachGlass;
let navigationRequest = 0;
let navigationRead = null;
let dismissConfirmation = null;
let readingsStatus;
let lastReading = 0;
let readingError = '';
let readingRequest = 0;
let polling = false;
let clientAddressRefresh = 0;
let navigationTimer = 0;
let navigationWatchdog = 0;
let navigationStatus;
let sessionEpoch = 0;
const retainedViews = new Map();
const operations = new Map();
const smsDrafts = new Map();
const smsSelections = new Map();
const scrollPositions = new Map();
let keyboardNavigation=false;
let configTasks;
const configure=(kind,payload,revision,status,options)=>configTasks.run(kind,payload,revision,status,options);
const routerUi=routerPages({apply,configure,editableDraft,acceptDraft,render,confirm,call,luci,getSnapshot:()=>snapshot});
const devicesUi=devicePages({physicalPortReadings,refresh:()=>refreshReadings(true),apply,configure,reload:()=>render(true),call});
const systemUi=systemPages({form:routerUi.form,call,apply,outlet,confirm,errorPage,fail,showFreshness,recordOtaRead:()=>{lastReading=Date.now();readingError='';showFreshness();},getSnapshot:()=>snapshot,isBusy:()=>busy,build,luci,themes,root,setTheme});
function navigateToRoute(path) {
  const nextHash = path.startsWith('#') ? path : '#' + path;
  if (nextHash === location.hash) return;
  const oldURL = location.href;
  history.pushState({siosFrom: location.hash}, '', nextHash);
  window.dispatchEvent(new HashChangeEvent('hashchange', {oldURL, newURL: location.href}));
}
const notifyUi = createNotificationSystem({call, hasSession, navigate: navigateToRoute, notify, confirm});
document.addEventListener('keydown',()=>{keyboardNavigation=true;},true);
document.addEventListener('pointerdown',()=>{keyboardNavigation=false;},true);
function detailMethod(route) {
  if(route.base==='devices/dhcp')return 'lan';
  if (route.base === 'system/about' && !feature('swrt') && supports('device_identity')) return 'device_identity';
  if (route.base === 'system/agent') return 'agent_status';
  if (['system/battery','system/photonicat','system/usb','system/buttons','system/lights'].includes(route.base)) return 'hardware_status';
  if (route.base === 'system/notifications') return 'notifications_status';
  if (route.base === 'system/debug') return 'wifi_radios';
  if (['system/plugins','system/plugin','system/plugin-services'].includes(route.base)) return 'plugins_list';
  if(route.base==='system/account')return 'admin_info';
  if(['devices/access','devices/paused'].includes(route.base))return 'client_access';
  if(route.base==='devices/client'&&clientMac(route.params.get('device')))return 'lan';
  if(route.id==='internet/diagnostics')return 'diagnostics';
  if(route.base==='system/backup')return 'backup_info';
  if(route.base==='system/reboot')return 'reboot_schedule';
  if(route.base==='system/time')return 'system_time';
  if(route.base.startsWith('internet/ipv6'))return 'ipv6';
  if(route.base==='internet/dns'||route.base.startsWith('internet/dns/'))return 'dns';
  if(route.base.startsWith('internet/multicast'))return 'multicast';
  if(route.base.startsWith('internet/iptv'))return 'iptv';
  if(route.base.startsWith('internet/lan/vlan'))return 'lan_vlan';
  if(['internet/mode','internet/mode/setup'].includes(route.base))return 'network_mode';
  if(route.base==='internet/multiwan')return 'multiwan';
  if(route.base==='internet/aggregation')return 'aggregation';
  if(route.base==='internet/repeater'||route.base==='internet/repeater/setup')return 'repeater';
  if(route.base==='internet/usb/tether'||route.base==='internet/usb/tether/setup')return 'usb_tether';
  if(route.base==='internet/usb/output'||route.base==='internet/usb/output/setup')return 'usb_output';
  if(route.base==='internet/acceleration/qos')return 'hnat_qos';
  if(route.base==='internet/acceleration')return 'flow_acceleration';
  if(['internet/sqm','internet/sqm/setup'].includes(route.base))return 'sqm';
  if(route.base==='internet/ddns')return 'ddns';
  if(['internet/wireguard','internet/wireguard/standard','internet/wireguard/setup','internet/wireguard/import'].includes(route.base))return 'wireguard';
  if(route.base==='internet/lan'||route.base.startsWith('internet/lan/binding'))return 'lan';
  if(['internet/firewall/upnp','internet/firewall/upnp/setup'].includes(route.base))return 'upnp';
  if(route.base.startsWith('internet/firewall'))return 'firewall';
  if(route.id==='wifi/guest')return 'guest';
  if(route.base==='wifi/power')return 'wifi_power';
  if(route.base==='wifi/radios'||route.base.startsWith('wifi/radio/'))return 'wifi_radios';
  if (route.base === 'overview') return '';
  if (['internet/wired','internet/wired/setup','internet/ports'].includes(route.base)) return 'wired';
  if (['internet/cellular/modem','internet/cellular/mobile-network','internet/cellular/signaling'].includes(route.base)) return '';
  if (route.base.startsWith('internet/cellular')) return 'cellular';
  if (route.tab === 'wifi') return 'wireless';
  return route.base==='system/update' ? 'ota_status' : '';
}
function readRouteDetails(route, method, args, signal) {
  if(route.base==='system/usb'&&feature('swrt')&&supports('usb_tether')){
    return Promise.all([call(method,args,signal),call('usb_tether',{},signal).catch(error=>{
      if(error.code==='session'||signal?.aborted)throw error;
      return null;
    })]).then(([data,tether])=>({...data,tether}));
  }
  if(method==='plugins_list')return packageRead(call,method,args,signal);
  if (route.base === 'wifi/scan') {
    return Promise.all([
      call(method,args,signal),
      call('guest',{},signal).catch(error => {
        if (error.code === 'session' || signal?.aborted) throw error;
        return {unavailable:true};
      })
    ]).then(([profiles,guest]) => ({profiles,guest}));
  }
  if (route.base==='system'&&integratedProfile()) {
    return Promise.all([call(method,args,signal),packageRead(call,'plugins_list',{menus:'0'},signal).catch(error=>{
      if(error.code==='session'||signal?.aborted)throw error;
      return {added:0};
    })]).then(([data,plugins])=>({...data,pluginCount:plugins.added}));
  }
  return readsRadioDetails(route) ? readBand(call,signal) : call(method,args,signal);
}
let selectedModem = '';
const isCellShortcut = route => route.base === 'internet/cellular/locks' && route.params.has('cell') && ['overview','internet/cellular/signal'].includes(route.parent);
const routeModem = route => isCellShortcut(route) ? route.params.get('modem') : selectedModem;
// These screens read configuration on entry or explicit refresh; age alone is not a failed request.
const manualMethods=new Set(['hnat_qos','dns','network_mode','lan_vlan','iptv','multicast','client_access','guest','backup_info','reboot_schedule','system_time','diagnostics','ddns','sqm','wireguard','upnp','aggregation','system_log','wifi_power','wifi_radios','repeater','usb_tether','usb_output','hardware_status','notifications_status','agent_status']);
const manualRead=route=>route.base==='devices/dhcp'||['internet/cellular/modem','internet/cellular/mobile-network','internet/cellular/signaling'].includes(route.base)||route.base==='system/account'||route.base==='system/guide'||route.base==='system/update'||route.base==='system/software'||route.base==='system/plugin'||route.base==='system/plugins'||route.base==='system/plugin-services'||route.base==='system/agent'||route.base==='system/logs'||route.base==='internet/firewall'||route.base==='internet/lan/bindings'||manualMethods.has(detailMethod(route));
let setupStartup, setupScreen;
const setupHash='#system/guide?setup=1';
const compactDock = matchMedia('(max-width: 46rem), (pointer: coarse) and (max-device-width: 37rem)');
const systemPalette = matchMedia('(prefers-color-scheme: dark)');
const reduceThemeMotion = matchMedia('(prefers-reduced-motion: reduce)');
let paletteTimer;
let savedTheme;
try { savedTheme = localStorage.getItem('sios-theme'); } catch {}
root.dataset.theme = Object.hasOwn(themes, savedTheme) ? savedTheme : 'system';
root.dataset.palette = resolvedPalette(root.dataset.theme);
systemPalette.addEventListener('change', () => applyPalette(root.dataset.theme));

function outlet() { return el('p',{class:'form-status',role:'status','aria-live':'polite'}); }

function errorPage(title,message) {
  return settingsPage(pageMessage(title,message,{tone:'error',
    action:button('重试',()=>{ void render(true); },{icon:'refresh-cw'})}));
}

function editableDraft(form,status,key,revision,reset = ()=>{}) {
  status.textContent = retainDraft(form,key,revision);
  form.dataset.operation = key;
  const discard = button('放弃修改',()=>apply(discard,status,async()=>{
    discardDraft(form); await reset(); status.textContent = '已恢复设备配置。';
  }));
  form.querySelector('.form-buttons').append(discard);
  const update = ()=>{ discard.hidden = !hasFormDraft(form); };
  form.addEventListener('draftchange',update);
  update();
}

function notify(message) {
  clearTimeout(timer);
  notice.textContent = message;
  const wasHidden = notice.hidden;
  notice.hidden = false;
  if (wasHidden) viewMotion(notice, 'feedback');
  timer = setTimeout(() => { notice.hidden = true; },4300);
}

function fail(err) {
  if (err.code === 'session' && hasSession()) endSession(err.message);
}
onSessionExpired(endSession);

function showFreshness(error,route=routeInfo(pageKey || location.hash)) {
  const manual=manualRead(route);
  if (error) readingError = (error.code === 'offline' ? '连接中断' : '状态更新失败') + (manual?'，请重新读取':'，正在重试');
  if (!readingsStatus || !hasSession()) return;
  const stale = !!readingError || !manual && !!lastReading && Date.now()-lastReading > 12000;
  layout.toggleAttribute('data-readings-stale',stale);
  layout.querySelector('.mobile-carrier')?.refresh?.(snapshot,stale);
  layout.querySelector('.pcat-cell')?.refresh(snapshot?.power,stale);
  readingsStatus.dataset.stale = String(stale);
  const time = lastReading ? new Date(lastReading).toLocaleTimeString('zh-CN',{hour12:false}) : '';
  readingsStatus.querySelector('span').textContent = stale
    ? (readingError || '读数已过期，正在更新')+(time ? ' · 显示 '+time+' 的最后读数' : '')
    : time && manual ? '上次读取于 '+time : time ? (['dial','locks','sms','at'].includes(route.base.split('/')[2])
      ? '设备连接确认于 ' : '更新于 ')+time : '正在读取设备状态…';
  readingsStatus.querySelector('span').setAttribute('aria-live',stale ? 'polite' : 'off');
  readingsStatus.querySelector('button').hidden = !stale;
}

function apply(control, status, work) {
  if (control.dataset.pending) return;
  const restoreFocus=keyboardNavigation&&document.activeElement===control;
  const scope = control.closest('[data-operation]')?.dataset.operation;
  if (scope && operations.has(scope)) return operations.get(scope);
  const screen = control.closest('.page-pane')?.firstElementChild;
  if (screen?.viewKey) {
    screen.pending = (screen.pending || 0)+1;
    retainedViews.set(screen.viewKey,screen);
  }
  const epoch = sessionEpoch;
  const buttons = [...(control.closest('form')?.querySelectorAll('button') || [control])]
    .filter(item => !item.disabled);
  const switches = buttons.filter(item => item.matches('[role="switch"]'));
  switches.forEach(item => item.setAttribute('data-saving',''));
  buttons.forEach(item => { item.disabled = true; });
  control.dataset.pending = '1';
  status?.classList.remove('error');
  if(status)status.textContent='';
  busy++;
  const task = Promise.resolve().then(work).catch(err => {
    if (epoch === sessionEpoch) {
      if(status){status.classList.add('error');status.textContent=err.message;}
      else operationNotice().show('error',err.message || '操作失败');
      fail(err);
    }
    return false;
  }).finally(() => {
    busy--;
    delete control.dataset.pending;
    switches.forEach(item => item.removeAttribute('data-saving'));
    buttons.forEach(item => { item.disabled = false; });
    if(restoreFocus){
      const refocus=()=>{if(control.isConnected&&document.activeElement===document.body&&!document.querySelector('dialog[open]'))control.focus({preventScroll:true});};
      const closing=document.querySelector('dialog[open]:has(form[inert])');
      if(closing)closing.addEventListener('close',refocus,{once:true});else refocus();
    }
    control.closest('form')?.refreshAvailability?.();
    control.closest('[data-operation]')?.refreshAvailability?.();
    if (scope && operations.get(scope) === task) operations.delete(scope);
    if (screen) screen.pending = Math.max(0,(screen.pending || 0)-1);
    if (epoch === sessionEpoch && screen && !screen.pending &&
      (screen.isConnected || screen.refreshOnReturn || activeView?.firstElementChild?.viewKey === task.route)) retainedViews.delete(task.route);
  });
  task.screen = screen;
  task.route = screen?.viewKey;
  if (scope) operations.set(scope,task);
  return task;
}

function bindPendingOperations(screen) {
  for (const owner of screen.querySelectorAll('[data-operation]')) {
    const task = operations.get(owner.dataset.operation);
    if (!task || task.screen === screen) continue;
    const controls = [...owner.querySelectorAll('input,select,textarea,button')].filter(node=>!node.disabled);
    controls.forEach(node=>{node.disabled=true;});
    void task.finally(()=>{
      controls.forEach(node=>{node.disabled=false;});
      owner.refreshAvailability?.();
      if (screen.isConnected) void refreshReadings();
    });
  }
}

const dialogViewport = window.visualViewport;
let viewportFrame = 0;
let focusFrame = 0;

function revealDialogInput() {
  cancelAnimationFrame(focusFrame);
  focusFrame = requestAnimationFrame(() => {
    const field = document.activeElement;
    if (!field?.matches('input:not([type=checkbox], [type=radio]), textarea, [contenteditable="true"]')) return;
    const dialog = field.closest('dialog[open]');
    if (!dialog || dialogViewport?.scale > 1) return;
    const body = field.closest('.dialog-body, .choice-scroll');
    const scroll = body && body.scrollHeight > body.clientHeight &&
      getComputedStyle(body).overflowY === 'auto' ? body : dialog;
    if (scroll.scrollHeight <= scroll.clientHeight) return;
    const area = scroll.getBoundingClientRect();
    const control = field.getBoundingClientRect();
    const top = Math.max(area.top, dialogViewport?.offsetTop ?? 0) + 8;
    const bottom = Math.min(area.bottom, (dialogViewport?.offsetTop ?? 0) +
      (dialogViewport?.height ?? innerHeight)) - 8;
    if (control.top < top) scroll.scrollTop += control.top - top;
    else if (control.bottom > bottom) scroll.scrollTop += control.bottom - bottom;
  });
}

function queueDialogViewport() {
  if (viewportFrame) return;
  viewportFrame = requestAnimationFrame(() => {
    viewportFrame = 0;
    const zoomed = dialogViewport?.scale > 1;
    const height = zoomed ? innerHeight : (dialogViewport?.height ?? innerHeight);
    const top = zoomed ? 0 : (dialogViewport?.offsetTop ?? 0);
    root.style.setProperty('--dialog-viewport-top', `${top}px`);
    root.style.setProperty('--dialog-viewport-height', `${height}px`);
    root.style.setProperty('--dialog-viewport-bottom', `${Math.max(0, innerHeight - top - height)}px`);
    root.toggleAttribute('data-dialog-short', height < 330);
    root.toggleAttribute('data-dialog-very-short', height < 205);
    revealDialogInput();
  });
}

dialogViewport?.addEventListener('resize', queueDialogViewport);
dialogViewport?.addEventListener('scroll', queueDialogViewport);
window.addEventListener('resize', queueDialogViewport);
document.addEventListener('focusin', event => {
  if (event.target.closest?.('dialog[open]')) revealDialogInput();
});
queueDialogViewport();

function confirm(title, detail, label, danger = false, owner = null, {symbol,option} = {}) {
  if (!hasSession() || (!setupScreen?.isConnected && (!layout || key() !== pageKey)) || (owner && !owner.isConnected)) return Promise.resolve(false);
  dismissConfirmation?.();
  return new Promise(resolve => {
    const dialog = el('dialog',{class:symbol?'confirmation-with-symbol':null,
      'aria-labelledby':'confirmation-title','aria-describedby':'confirmation-detail'});
    const form = el('form',{method:'dialog',class:'dialog-frame'},
      el('header',{class:'dialog-header'},
        symbol?el('span',{class:'confirmation-symbol','aria-hidden':'true'},icon(symbol)):null,
        el('h2',{id:'confirmation-title'},title)),
      el('div',{class:'dialog-body'},el('p',{id:'confirmation-detail'},detail),option || null),
      el('div',{class:'actions dialog-footer'},
        el('button',{class:'btn',value:'cancel',autofocus:true},'取消'),
        el('button',{class:'btn btn-primary'+(danger ? ' destructive-confirm' : ''),value:'proceed'},label)));
    dialog.append(form);
    document.body.append(dialog);
    const animate=surfaceMotion(dialog,'dialog');
    const dismiss=()=>{
      if(dismissConfirmation===dismiss)dismissConfirmation=null;
      animate.cancel();
      if(dialog.open)dialog.close();
      dialog.remove();
      resolve(false);
    };
    dismissConfirmation=dismiss;
    let closing=false;
    const close=value=>{
      if(closing)return;
      closing=true;form.inert=true;
      // Commit the user's decision immediately so operation locks and retained
      // forms are established even if browser Back occurs during the exit fade.
      resolve(value==='proceed');
      animate(false,()=>dialog.close(value));
    };
    form.addEventListener('submit',event=>{event.preventDefault();close(event.submitter?.value||'cancel');});
    dialog.addEventListener('cancel',event=>{event.preventDefault();close('cancel');});
    dialog.addEventListener('close', dismiss,{once:true});
    dialog.showModal();
    animate(true);
  });
}

function resolvedPalette(mode) {
  return mode === 'system' ? (systemPalette.matches ? 'dark' : 'light') : mode;
}

function applyPalette(mode) {
  const palette = resolvedPalette(mode);
  if (palette !== root.dataset.palette && !reduceThemeMotion.matches && !document.hidden) {
    root.setAttribute('data-changing-palette', '');
    clearTimeout(paletteTimer);
    paletteTimer = setTimeout(() => root.removeAttribute('data-changing-palette'), 260);
  }
  root.dataset.palette = palette;
  root.dataset.theme = mode;
}

function setTheme(value) {
  applyPalette(value);
  try { localStorage.setItem('sios-theme',value); } catch {}
  layout?.querySelector('.theme-menu')?.syncTheme();
  activeView?.firstElementChild?.syncTheme?.();
}

function themePicker() {
  const control = select('theme',themes,root.dataset.theme);
  control.setAttribute('aria-label','外观');
  control.addEventListener('change', () => setTheme(control.value));
  const picker = el('span',{class:'theme-picker'},control);
  enhanceControls(picker);
  return picker;
}

let finishEntry;

function showSiosEntry(onCovered) {
  finishEntry?.();
  const gsap = globalThis.gsap;
  if (!gsap || reducedMotion.matches || document.hidden) {
    onCovered?.();
    return;
  }

  const traces = svg('svg',{class:'sios-entry-traces',viewBox:'0 0 532 479'});
  // Draw through the original logo mask. These strokes extend past its
  // edges so the revealed part already has its final weight.
  const paths = [
    ['M34 488 V84',82],
    ['M-16 31 H497 V337 Q497 445 414 445 H345',100],
    ['M99 71 Q146 211 189 241 L300 345',108],
    ['M272 60 Q229 242 55 357',112],
    ['M445 62 Q364 314 147 444',120],
    ['M339 201 L480 366',116],
  ].map(([d,width])=>svg('path',{d,'stroke-width':width,pathLength:'1',
    'stroke-dasharray':'1','stroke-dashoffset':'1'}));
  const interior = 'M75 84H459V345L442 380H374V479H75Z';
  const defs = svg('defs',{});
  const inner = svg('clipPath',{id:'sios-entry-inner'});
  inner.append(svg('path',{d:interior}));
  const outer = svg('clipPath',{id:'sios-entry-outer'});
  outer.append(svg('path',{d:'M0 0H532V479H0Z '+interior,'clip-rule':'evenodd'}));
  defs.append(inner,outer);
  paths[1].setAttribute('clip-path','url(#sios-entry-outer)');
  const crossing = svg('g',{'clip-path':'url(#sios-entry-inner)'});
  crossing.append(...paths.slice(2));
  traces.append(defs,...paths.slice(0,2),crossing);
  const signal = el('span',{class:'sios-entry-signal'});
  const symbol = el('div',{class:'sios-entry-symbol'},traces,signal);
  const wordmark = el('span',{class:'sios-entry-wordmark'},'Sios');
  const cover = el('div',{class:'sios-entry','aria-hidden':'true'},
    el('div',{class:'sios-entry-mark'},symbol,wordmark));
  const events = new AbortController();
  const reversing = Boolean(onCovered);
  let ready = false;
  let assembled = false;
  let coverFade;
  const swap = () => {
    const show = onCovered;
    onCovered = null;
    show?.();
  };
  const finish = () => {
    events.abort();
    timeline.kill();
    sweep.kill();
    coverFade?.cancel();
    cover.remove();
    finishEntry = null;
    swap();
  };
  const timeline = gsap.timeline({paused:true});
  const sweep = gsap.fromTo(signal,{x:0,xPercent:-110},{xPercent:110,duration:1.1,
    ease:'none',repeat:-1,repeatDelay:.45,paused:true,immediateRender:false});

  // Keep the dissolve on the compositor while the destination paints.
  const fadeCover = (from,to,duration,easing,done) => {
    coverFade?.cancel();
    coverFade = cover.animate([{opacity:from},{opacity:to}],{duration,easing,fill:'both'});
    if (done) coverFade.onfinish = done;
  };
  const reveal = () => fadeCover(1,0,250,'ease-out',finish);

  finishEntry = finish;
  document.body.append(cover);
  const interrupt = {capture:true,signal:events.signal};
  document.addEventListener('pointerdown',finish,interrupt);
  document.addEventListener('keydown',finish,interrupt);
  document.addEventListener('visibilitychange',()=>{if(document.hidden)finish();},interrupt);
  reducedMotion.addEventListener('change',()=>{if(reducedMotion.matches)finish();},interrupt);

  timeline
    .addLabel('connect',.05)
    .to(paths.slice(0,2),{attr:{'stroke-dashoffset':0},duration:.44,stagger:.055,ease:'power2.out'},'connect')
    .to(paths.slice(2),{attr:{'stroke-dashoffset':0},duration:.34,stagger:.035,ease:'power2.out'},'connect+=.16')
    .addLabel('resolve',.42)
    .to(wordmark,{opacity:1,duration:.25,ease:'power2.out'},'resolve');

  if (reversing) {
    timeline
      .call(()=>fadeCover(1,0,150,'ease-in',finish),[],.15)
      .progress(1,true);
    fadeCover(0,1,250,'ease-in',()=>{swap();timeline.reverse();});
    return;
  }
  fadeCover(0,1,150,'ease-out');
  timeline.call(()=>{
    assembled = true;
    if (ready) reveal();
    else sweep.play();
  },[],.62).play();
  return () => {
    // Let the destination paint before beginning the dissolve.
    requestAnimationFrame(()=>requestAnimationFrame(()=>{
      if (events.signal.aborted) return;
      ready = true;
      if (assembled) reveal();
    }));
  };
}

function loginScreen(message = '') {
  document.title = 'Sios · 网络面板';
  const name = el('input',{name:'username',autocomplete:'username',value:'root',required:true});
  try{name.value=localStorage.getItem('sios-admin-name')||'root';}catch{}
  const password = el('input',{id:'login-password',type:'password',name:'password',autocomplete:'current-password'});
  const status = outlet();
  const submit = button('登录', () => {}, {primary:true,submit:true});
  password.setAttribute('aria-label','管理密码');
  const secretField=passwordField(password,'显示或隐藏密码');
  const help = el('div',{id:'login-password-help',class:'login-help-panel',hidden:true},
    el('p',{class:'login-password-help'},
      '新固件首次登录：默认账号 ',el('strong',{},'root'),'，密码留空。',
      el('span',{},'已设置密码的设备请使用现有密码。')));
  const helpIcon = svg('svg',{class:'login-help-chevron',viewBox:'0 0 20 20',width:'20',height:'20',
    fill:'none',stroke:'currentColor','stroke-width':'1.8','stroke-linecap':'round',
    'stroke-linejoin':'round','aria-hidden':'true',focusable:'false'});
  helpIcon.append(svg('path',{d:'m5.5 8 4.5 4.5L14.5 8'}));
  const helpButton = el('button',{class:'btn login-help-button',type:'button',title:'首次登录说明',
    'aria-label':'首次登录说明','aria-expanded':'false','aria-controls':help.id},helpIcon);
  const animateHelp = foldMotion(help);
  const setHelp = (open) => {
    helpButton.setAttribute('aria-expanded',String(open));
    animateHelp(open);
  };
  helpButton.addEventListener('click',() => setHelp(!animateHelp.isOpen()));
  const actions = el('div',{class:'login-actions'},submit,helpButton);
  const passwordRow = el('div',{class:'login-password-row'},el('label',{for:password.id},'管理密码'),secretField);
  const form = el('form',{},field('管理账号',name),passwordRow,el('div',{},actions,help),status);
  form.addEventListener('keydown',event => {
    if (event.key === 'Escape' && animateHelp.isOpen()) {
      event.preventDefault();
      setHelp(false);
      helpButton.focus();
    }
  });
  form.addEventListener('submit', event => {
    event.preventDefault();
    apply(submit,status,async () => {
      const secret = password.value;
      password.value = '';
      secretField.hide();
      await login(name.value,secret);
      try{localStorage.setItem('sios-admin-name',name.value);}catch{}
      const revealEntry = showSiosEntry();
      try { await render(); } finally { revealEntry?.(); }
    });
  });
  const lup = location.hash===setupHash ? null : el('a',{class:'side-link',href:luci},icon('external-link'),'打开 LuCI');
  const screen = el('main',{id:'main',class:'login-wrap'},
    el('div',{class:'toolbar login-toolbar'},themePicker()),
    el('section',{class:'login-box'},el('div',{class:'app-icon'},brandLogo()),el('h1',{},'Sios · 网络面板'),
      el('p',message ? {class:'muted',role:'alert'} : {class:'muted'},message || '使用设备管理账户登录'),
      el('div',{class:'group'},form),lup));
  app.replaceChildren(screen);
  viewMotion(screen.querySelector('.login-box'), 'login');
  viewMotion(screen.querySelector('.login-toolbar'), 'feedback');
  if (message) {
    const heading = app.querySelector('.login-box h1');
    heading.tabIndex = -1;
    heading.focus({preventScroll:true});
  }
}

function endSession(message = '', animateExit = false) {
  finishEntry?.();
  dismissConfirmation?.();
  notifyUi.resetSession();
  clearOperationNotices();
  navigationRead?.abort();navigationRead=null;
  closeWifiShare();
  closePicker();devicesUi.clear();routerUi.clear();systemUi.clearPreferences();activeView?.firstElementChild?.dispose?.();
  configTasks?.dispose();configTasks=null;
  sessionEpoch++;
  setupStartup=null;
  setupScreen?.dispose();
  setupScreen=null;
  retainedViews.clear();
  operations.clear();
  clearTimeout(navigationTimer);
  clearTimeout(navigationWatchdog);
  clearTimeout(timer);
  notice.hidden = true;
  clearSession();
  snapshot = null;
  detachGlass?.();
  layout = null;
  activeView = null;
  pageKey = '';
  scrollPositions.clear();
  directoryQueries.clear();
  clearDrafts();
  smsDrafts.clear();
  smsSelections.clear();
  lastReading = 0;
  readingError = '';
  readingsStatus = null;
  polling = false;
  navigationRequest++;
  selectedModem = '';
  generation++;
  if (animateExit) {
    app.inert = true;
    showSiosEntry(()=>{app.inert = false;loginScreen(message);});
  } else {
    loginScreen(message);
  }
}

function navigation(compact) {
  const motion = compact ? null : matchMedia('(prefers-reduced-motion: no-preference)');
  return el('nav',{class:(compact ? 'mobile-nav' : 'top-nav')+' glass tab-bar','data-liquid':'',
    'aria-label':compact ? '移动端导航' : '主导航'},
    el('span',{class:'tab-lens','aria-hidden':'true'}),
    Object.entries(pages).filter(([id])=>routeVisible(id)).map(([id,[label,glyph]]) => {
      const link = el('a',{href:'#'+id,'data-tab':id,title:compact?null:label},icon(glyph),el('span',{},label));
      if (motion) {
        let pressTimer;
        link.addEventListener('pointerdown',event => {
          if (event.pointerType !== 'mouse' || event.button !== 0 || !motion.matches) return;
          // A quick click needs one paint plus the 80 ms CSS press transition.
          link.setAttribute('data-dock-press','');
          clearTimeout(pressTimer);
          pressTimer = setTimeout(() => link.removeAttribute('data-dock-press'),100);
        });
      }
      return link;
    }));
}

function showTab(bar,key) {
  bar.style.setProperty('--tabs',Object.keys(pages).filter(routeVisible).length);
  const index = Object.keys(pages).filter(routeVisible).indexOf(key);
  if (bar.dataset.selectedTab===key) return;
  const previous=Object.keys(pages).filter(routeVisible).indexOf(bar.dataset.selectedTab);
  // First paint selects the destination in place. After that every real tab
  // change has the same brief feedback, without restarting on RPC completion.
  bar.toggleAttribute('data-slide-tab',previous>=0);
  bar.dataset.selectedTab=key;
  bar.style.setProperty('--tab',index);
  for (const anchor of bar.querySelectorAll('a'))
    anchor.toggleAttribute('data-selected',anchor.dataset.tab === key);
}

function selectTab(key) {
  key = navTab(routeInfo(key));
  for (const bar of layout.querySelectorAll('.tab-bar')) {
    showTab(bar,key);
    for (const anchor of bar.querySelectorAll('a')) {
      if (anchor.hash === '#'+key) anchor.setAttribute('aria-current','page');
      else anchor.removeAttribute('aria-current');
    }
  }
}

function setPendingTab(key) {
  key = key ? navTab(routeInfo(key)) : null;
  // The visual destination follows the latest tap immediately. aria-current
  // continues to describe the page actually displayed until its data arrives.
  for (const bar of layout.querySelectorAll('.tab-bar'))
    showTab(bar,key || navTab(routeInfo(pageKey || location.hash)));
  for (const link of layout.querySelectorAll('.tab-bar a'))
    link.toggleAttribute('data-pending',link.hash === '#'+key);
}

function roleName(info) {
  return info?.role === 'lan' ? 'LAN' : info?.role === 'wan' ? 'WAN' : info?.carrier===true ? '正在识别' : info?.carrier===false ? '未插线':'未确认';
}

function cellularDetail(radio) {
  if (radio.pending && radio.age == null) return '正在采集信号';
  if (radio.stale) return '信号数据已过期';
  if (radio.pending) return '正在采集信号';
  if (radio.cell) return [radio.cell.band,radio.bearer].filter(value=>value && value !== '—').join(' · ');
  return radio.model ? '暂无信号读数' : '尚无蜂窝数据';
}

function metrics(entries) {
  return el('dl',{class:'usage-strip'},entries.map(([label,value,glyph]) =>
    el('div',{},el('dt',{},glyph ? icon(glyph) : null,label),el('dd',{},value))));
}

function svg(tag, attrs) {
  const element = document.createElementNS('http://www.w3.org/2000/svg',tag);
  for (const [key,value] of Object.entries(attrs)) element.setAttribute(key,value);
  return element;
}

const trafficUi = trafficComponents({el,svg,bytes,chartPathMotion});

const uplinkStates = {
  default:'默认上联',ready:'接口已连接',registered:'已注册',lan:'网口用作 LAN',
  unplugged:'未接网线',down:'未连接',reading:'正在读取',stale:'数据已过期',unknown:'状态未知'
};
const bandLabels = {'2g':'2.4 GHz','5g':'5 GHz','6g':'6 GHz'};

function wirelessIsMlo(ap) {
  if (!ap || typeof ap !== 'object') return false;
  return ap.mlo === true || ap.mld === true || (Array.isArray(ap.links) &&
    new Set(ap.links.map(link=>link?.link_id).filter(Number.isInteger)).size > 1);
}

const repeaterRoles = {backup:'中继备用',active:'中继上网',connecting:'中继连接中',checking:'中继检测中',
  unreachable:'中继无法上网',conflict:'中继网段冲突',no_gateway:'中继缺少网关'};

function wirelessNetworkGroups(lan, wifiBands) {
  const rows = Array.isArray(lan?.wireless) ? lan.wireless.filter(row=>row && typeof row === 'object') : [];
  const groups = [];
  const byKey = new Map();
  const unify = wifiBands == null ? lan?.controls?.bandUnifyEnabled === true
    : wifiBands.supported !== false && wifiBands.known === true && wifiBands.enabled === true;
  const validBand = row => Object.hasOwn(bandLabels,row.band);
  const stateRows = rowsForGroup => {
    const states = new Set(rowsForGroup.map(row=>typeof row.active === 'boolean' ? row.active : null));
    if (states.size > 1) return states.has(null) ? '部分状态未知' : '启停状态不同';
    if (states.has(true)) return '已启用';
    if (states.has(false)) return '未启用';
    return '状态未知';
  };
  const add = (key, row, mlo = false) => {
    let group = byKey.get(key);
    if (!group) {
      group = {key,rows:[],mlo};
      byKey.set(key,group);
      groups.push(group);
    }
    group.rows.push(row);
  };
  const repeater = lan?.repeater;
  const repeatingBand = Object.hasOwn(bandLabels,repeater?.band) && Object.hasOwn(repeaterRoles,repeater?.role)
    ? repeater.band : null;
  for (const row of rows) {
    if (row.band===repeatingBand && !wirelessIsMlo(row)) continue;
    const mlo = wirelessIsMlo(row) || row.band === 'mlo';
    const ssid = typeof row.ssid === 'string' && row.ssid.length ? row.ssid : '';
    if (mlo) {
      add('mlo:'+((ssid || row.id || 'network')),row,true);
      continue;
    }
    // SSID groups are for display only. The radio policy decides the label.
    const sameSsid = ssid && rows.some(other=>other !== row && !wirelessIsMlo(other) && other.ssid === ssid && other.band!==repeatingBand &&
      validBand(other) && validBand(row) && other.band !== row.band);
    const key = sameSsid ? 'shared:'+ssid : 'band:'+(validBand(row) ? row.band : row.id || rows.indexOf(row));
    add(key,row,false);
  }
  if (repeatingBand) add('repeater',{band:repeatingBand,ssid:repeater.ssid});
  groups.sort((left,right)=>{
    const rank = group => {
      if (group.mlo) return 99;
      const bands = group.rows.map(row=>row.band).filter(band=>bandLabels[band]);
      return Math.min(...bands.map(band=>Object.keys(bandLabels).indexOf(band)).filter(value=>value >= 0),98);
    };
    return rank(left)-rank(right);
  });
  return groups.map(group=>{
    if (group.key==='repeater') return {title:repeater.ssid || 'Wi-Fi 中继',href:'#internet/repeater',
      detail:bandLabels[repeatingBand]+' · Wi-Fi 中继',state:repeaterRoles[repeater.role],rows:group.rows,mlo:false};
    const rowsForGroup = group.rows;
    const names = [...new Set(rowsForGroup.map(row=>row.ssid).filter(name=>typeof name === 'string' && name.length))];
    const bands = [...new Set(rowsForGroup.map(row=>row.band).filter(band=>bandLabels[band]))];
    const shared = !group.mlo && bands.length > 1;
    const paired = unify && bands.length === 2 && bands.includes('2g') && bands.includes('5g');
    const title = names.join('、') || (group.mlo ? 'MLO 网络' : bands.map(band=>bandLabels[band]).join(' + ') || '无线网络');
    const href = group.mlo ? '#wifi/bands' : shared ? (integratedProfile() ? '#wifi/bands' : '#wifi/shared') : '#wifi/'+(bands[0] || '');
    const detail = !names.length ? '名称暂不可用 · 查看无线设置' : group.mlo ? 'Wi‑Fi 7 · MLO' : shared ? bands.map(band=>bandLabels[band]).join(' + ')+(bands.length===3?' · 三频同名':paired?' · 双频合一':' · 双频同名') :
      (bands[0] ? bandLabels[bands[0]]+' · '+(rowsForGroup.length > 1 ? '选择主网络' : '名称与密码') : '查看无线设置');
    return {title,href,detail,state:stateRows(rowsForGroup),mlo:group.mlo,rows:rowsForGroup};
  });
}

function temperatureBadge(label,sample) {
  const {text,hint} = temperatureReading(sample);
  return el('div',{class:'temperature-badge','data-stale':hint ? '' : null,title:hint},
    icon('thermometer'),el('span',{},label),el('strong',{},rollingReading(el,text)),
    hint ? el('span',{class:'sr-only'},hint) : null);
}

function replaceActiveView(content) {
  stopViewMotion(activeView);
  if(activeView.firstElementChild!==content){
    closeWifiShare();
    activeView.firstElementChild?.dispose?.();
  }
  closePicker();
  activeView.replaceChildren(content);
  enhanceControls(content);
  content.mount?.();
}

const signalFields = [['RSRP','rsrp','dBm'],['RSRQ','rsrq','dB'],['SINR','sinr','dB']];

function summaryCard(title, glyph, target, ...content) {
  const heading = [icon(glyph),el('h2',{},title)];
  const href=typeof target==='string'?target:target?.href;
  return el('section',{class:'summary-card summary-'+glyph,'data-reading-key':title},
    href ? el('a',{class:'summary-heading',href},heading,target.label?el('span',{class:'summary-destination'},target.label):null,icon('chevron-right'))
      : el('div',{class:'summary-heading'},heading),content);
}

function largeReading(value,unit = '') {
  return el('span',{class:'large-reading'},rollingReading(el,value),unit ? el('small',{},unit) : null);
}

function radioOverview(data,radio) {
  const cell = radio.cell;
  const report = carrierAggregation(data.radio,radio.tech);
  const groups = report.groups.filter(group => group.components.length);
  const components = groups.flatMap(group => group.components);
  const summary = groups.map(group => {
    const down = carrierBandwidthLabel([group],'dl','configured');
    return [carrierGroupLabel(group),down].filter(Boolean).join(' · ');
  });
  if (!groups.length) {
    const down = carrierBandwidthLabel(report.groups,'dl','configured');
    if (down) summary.push(down);
  }
  if (report.dual) summary.push('LTE + NR 双连接');
  return summaryCard('蜂窝信号','cellular','#internet/cellular/signal',
    el('p',{class:'summary-caption'},[radio.operator,networkLabel(data.radio,radio)].filter(Boolean).join(' · ')||'暂无蜂窝读数'),
    el('dl',{class:'radio-readings'},signalFields.map(([name,key,unit])=>el('div',{},el('dt',{},name),el('dd',{},largeReading(labelValue(cell?.[key]),unit))))),
    el('div',{class:'signal-summary'},el('strong',{},cell?.band||'频段未知'),
      el('span',{},summary.join(' · ') || carrierStatusLabels[report.state]),
      components.length ? el('ul',{class:'carrier-band-chips','aria-label':'聚合载波频段'},components.map(row => {
        const band = row.band?.toUpperCase() || '频段未知';
        const detail = [row.role==='pcc'?'主载波':'副载波',band,
          Number.isFinite(row.dlBandwidthMHz)?`${row.dlBandwidthMHz} MHz`:'',
          row.role==='scc' && row.configured && row.active===false?'准备状态':''].filter(Boolean).join(' · ');
        return el('li',{'data-reading-key':`${row.rat}-${row.channel}`,title:detail,'aria-label':detail},band);
      })) : null),
    radio.stale||!cell?hint(cellularDetail(radio)):null, homeNeighbors(data.radio));
}

function trafficOverview(usage,plot = el('div',{'data-reading-key':'traffic-plot'})) {
  const {today,month}=usageTotals(usage);
  const direction=(label,key,total)=>el('div',{class:'usage-direction'},
    el('span',{},label),el('span',{},bytes(total==null?null:usage?.[key])));
  const warning=!usage?'用量暂不可用':[
    usage.stale?'采集暂时中断':usage.observed===false?'当前无默认上网接口':'',
    usage.partialSample?'出口状态变化，本次速率暂不可用':'',
    usage.todayPartial||usage.monthPartial?'升级前的用量仅计入总量':'',
    usage.persistenceOk===false?'累计数据尚未保存':''
  ].filter(Boolean).join(' · ');
  return summaryCard('流量活动','activity',null,
    el('div',{class:'traffic-body'},plot,
    el('div',{class:'traffic-totals'},[['今日已用流量',today,'today'],['本月已用流量',month,'month']].map(([title,total,key])=>
      el('div',{class:'usage-period'},el('span',{class:'usage-title'},title),largeReading(bytes(total)),
        direction('下行',key+'DownBytes',total),direction('上行',key+'UpBytes',total))))),
    warning ? el('p',{class:'traffic-warning'},warning) : null);
}

function localOverview(data,model) {
  const counts = model.counts;
  const total = counts ? counts.wifi+counts.wired+counts.usb+counts.unknown : null;
  const networks = wirelessNetworkGroups(data.lan,data.wifi_bands);
  return summaryCard(feature('clients')?'无线与设备':'无线网络','wifi',supports('wireless')?'#wifi':'#devices',
    el('div',{class:'summary-networks'},networks.map(network=>{
      const stale = data.lan?.stale === true;
      const staleDetail = network.detail.includes(' · ') ? network.detail.split(' · ')[0]+' · 上次读取的名称' : '上次读取的名称';
      return settingRow(network.title,network.href,'wifi',stale ? '状态未知' : network.state,stale ? staleDetail : network.detail);
    }),
      !networks.length ? settingRow('无线设置','#wifi','wifi','查看') : null),
    feature('clients') && el('a',{class:'client-summary',href:'#devices'},
      el('span',{},largeReading(total == null ? '—' : total,'台'),el('span',{class:'summary-caption'},'已确认在线')),
      el('span',{class:'client-breakdown'},counts ? '无线 '+counts.wifi+' · 有线 '+counts.wired+(counts.usb ? ' · USB '+counts.usb : '')+(counts.unknown ? ' · 未识别 '+counts.unknown : '') : '等待设备信息')));
}

function portOverview(data) {
  const section = summaryCard('物理网口','ethernet-port','#devices/ports',physicalPortReadings(data));
  section.classList.add('home-ports');
  return section;
}

function deviceOverview(data,cellular) {
  const percent = number => Number.isFinite(number) && !data.system?.stale ? Math.max(0,Math.min(100,number)) : null;
  const memory = data.system?.memory;
  const resource = (label,number,detail) => {
    const value = percent(number);
    return el('div',{class:'resource-row'},
      el('div',{},el('span',{},label),el('strong',{},rollingReading(el,value == null ? '—' : Math.round(value)+'%'))),
      value == null ? el('div',{class:'resource-empty'}) : readingMeter(el,{value,label}),
      el('small',{class:'resource-detail'},detail || '当前读数暂不可用'));
  };
  const cpu = Number.isFinite(data.system?.cpu) ? '当前负载 '+Math.round(data.system.cpu)+'%' : null;
  const memoryDetail = Number.isFinite(memory?.usedBytes) && Number.isFinite(memory?.totalBytes) ?
    '已用 '+bytes(memory.usedBytes)+' / '+bytes(memory.totalBytes) : Number.isFinite(memory?.availableBytes) ? '可用 '+bytes(memory.availableBytes) : null;
  return summaryCard('本机状态','router','#system/about',
    el('div',{class:'temperature-readings'},temperatureBadge('设备温度',data.system),
      cellular ? temperatureBadge('模组温度',data.radio) : null),
    el('div',{class:'system-resources'},resource('处理器',data.system?.cpu,cpu),resource('内存',memory?.usedPercent,memoryDetail)),
    el('div',{class:'device-summary'},el('strong',{},data.board?.model || '路由器'),
      el('span',{},'已运行 '+(data.system?.stale ? '—' : uptime(data.system?.uptime)))));
}

function overview(data,details,route = routeInfo('overview')) {
  if (!data) return hint('正在读取连接状态…');
  const radio = servingRadio(data.radio,data.uplink?.mode);
  const model = topology(data,radio);
  if (route.id === 'overview/network') return topologyPanel(data);
  const plot=trafficUi.realtime(data.system);
  const preserved=new Set([plot]);
  const statusGroup=(sample,state,signal)=>el('div',{class:'summary-grid'},
    supports('cellular') && state.cellular.visible?radioOverview(sample,signal):null,
    supports('wireless')||feature('clients')?localOverview(sample,state):null,
    deviceOverview(sample,supports('cellular')&&state.cellular.visible));
  const showTraffic=feature('traffic');
  const showLinks=supports('wired')||supports('cellular');
  const screen=el('div',{class:'overview-summary'},
    statusGroup(data,model,radio),showLinks?connectionOverview(data,model,radio):null,
    showTraffic?trafficOverview(data.system?.traffic,plot):null,feature('ports')?portOverview(data):null);
  screen.updateOverview=fresh=>{
    const signal=servingRadio(fresh.radio,fresh.uplink?.mode),state=topology(fresh,signal);
    patchReadings(screen.querySelector('.summary-grid'),statusGroup(fresh,state,signal));
    if(showLinks)patchReadings(screen.querySelector('.connection-strip'),connectionOverview(fresh,state,signal));
    if(showTraffic){
      patchReadings(screen.querySelector('.summary-activity'),trafficOverview(fresh.system?.traffic),preserved);
      plot.update(fresh.system);
    }
    if(feature('ports'))patchReadings(screen.querySelector('.home-ports'),portOverview(fresh));
  };
  return screen;
}

function configurablePort(data,port) {
  const uplink=data.uplink;
  const name=uplink?.wan_device || 'wan';
  if(port && port.name!==name)return false;
  if(Object.hasOwn(portModes,uplink?.port_mode))return true;
  const ports=data.lan?.ports;
  const physical=port || (Array.isArray(ports) && ports.find(item=>item?.name===name));
  return /wan\s*\/\s*lan/i.test(physical?.label || '');
}

function connectionOverview(data,model,radio) {
  if(data.wan?.access_point){
    const attached=data.lan?.ports?.find(port=>port.name==='wan')?.carrier;
    return el('section',{class:'connection-strip','aria-label':'连接状态'},
      settingRow('有线接入点','#internet/mode','ethernet-port',linkState(attached),'WAN/LAN 桥接至上游'),
      model.cellular.visible?settingRow('本机蜂窝','#internet/cellular','cellular',networkLabel(data.radio,radio)||radio.tech||'','不转发客户端流量'):null);
  }
  const row=(kind,title,glyph,href,detail)=>{
    const status=connectionStatus(data,kind);
    const isDefaultRoute = status.families.length > 0 && ['online','connected'].includes(status.state);
    return el('a',{class:'connection-item',href,'data-reading-key':kind,'data-state':status.state,'data-default-route':isDefaultRoute},
      el('span',{class:'connection-icon'},icon(glyph)),
      el('span',{class:'connection-copy'},el('span',{class:'connection-name'},title),
        el('small',{},detail||status.health)),
      el('span',{class:'connection-result'},el('strong',{},status.label),
        el('small',{},isDefaultRoute?status.families.join(' / ')+' 默认出口':status.health)),icon('chevron-right'));
  };
  return el('section',{class:'connection-strip','aria-label':'连接状态'},
    model.wired.visible?row('wired',configurablePort(data)?'可配置网口':'有线 WAN','ethernet-port','#internet/wired',data.wan?.protocol==='pppoe'?'宽带拨号':'以太网连接'):null,
    model.cellular.visible?row('cellular','蜂窝网络','cellular','#internet/cellular',[radio.operator,networkLabel(data.radio,radio) || radio.tech].filter(Boolean).join(' · ')):null,
    !model.wired.visible&&!model.cellular.visible?hint('暂未读到可用连接，进入上网页查看。'):null);
}

import {signalingPage} from './signaling.js';
function internet(data, details, route) {
  if(route.base==='internet/cellular/signaling')return signalingPage({call,confirm});
  if(route.base==='internet/acceleration/qos')return qosPage(details,{call,apply,refreshNotices:notifyUi.refresh,clients:data?.lan?.devices||[]});
  if(route.base==='internet/acceleration')return flowAccelerationPage(details,{call,apply,configure,confirm});
  if (route.base === 'internet/cellular/mobile-network') return supports('mobile_network_status')
    ? mobileNetworkPage({call, confirm}) : errorPage('移动网络与APN', '设备尚未提供此功能。');
  if (route.base === 'internet/cellular/modem') return supports('modem_flash_status')
    ? modemPage({call, confirm}) : errorPage('Modem 刷入', '设备尚未提供此功能。');
  if (integratedProfile() && route.base === 'internet/cellular/dial') {
    return details?.data ? cellularSettings(details.data, {...route,base:'internet/cellular'})
      : errorPage('蜂窝网络',details?.error||'暂时无法读取蜂窝状态。');
  }
  if(data.wan?.access_point){
    if(route.base==='internet'){
      const directory=settingsPage(card('接入点设置',
        settingRow('整机工作模式','#internet/mode','router','有线 AP','管理地址与路由器模式恢复'),
        settingRow('主 Wi-Fi','#wifi','wifi','','管理桥接网络的名称和无线电')),
        card('连接与诊断',settingRow('物理网口','#devices/ports','ethernet-port','','查看链路状态与协商速率'),
          settingRow('网络诊断','#internet/diagnostics','activity','','检查默认出口与连通性'),
          settingRow('蜂窝网络','#internet/cellular','cellular',networkLabel(data.radio,servingRadio(data.radio)),'本机模组、SIM 卡与短信')));
      directory.classList.add('settings-directory');
      return directory;
    }
    if(!['internet/mode','internet/mode/setup','internet/diagnostics'].includes(route.base)&&!route.base.startsWith('internet/cellular'))return routerModeRequired();
  }
  if(route.id==='internet/diagnostics')return details?.data?diagnosticsPage(data,details.data,{call,apply,outlet}):errorPage('网络诊断',details?.error||'检测工具暂不可用。');
  if(route.base.startsWith('internet/ipv6'))return routerUi.page('ipv6',details,route);
  if(route.base.startsWith('internet/multicast'))return routerUi.page('multicast',details,route);
  if(route.base.startsWith('internet/iptv'))return routerUi.page('iptv',details,route);
  if(route.base.startsWith('internet/lan/vlan'))return routerUi.page('lan_vlan',details,route);
  if(['internet/mode','internet/mode/setup'].includes(route.base))return routerUi.page('network_mode',details,route);
  if(route.base.startsWith('internet/lan'))return routerUi.page('lan',details,route);
  if(detailMethod(route)==='dns')return routerUi.page('dns',details,route);
  if(['internet/repeater','internet/repeater/setup','internet/usb/tether','internet/usb/output'].includes(route.base))return routerUi.page(detailMethod(route),details,route);
  if(['internet/multiwan','internet/aggregation','internet/ddns','internet/sqm','internet/sqm/setup','internet/wireguard','internet/wireguard/standard','internet/wireguard/setup','internet/wireguard/import','internet/firewall/upnp','internet/firewall/upnp/setup'].includes(route.base))return routerUi.page(detailMethod(route),details,route);
  if(route.base.startsWith('internet/firewall'))return routerUi.page('firewall',details,route);
  if(route.base==='internet/ports'){
    if(!data?.uplink?.port_mode)return settingsPage(card('网口设置',hint('设备暂未提供网口角色配置能力。')));
    const content=wiredUi.ports(data.uplink,details?.data),screen=settingsPage(content);
    screen.updatePort=content.updatePort;return screen;
  }
  details ||= {};
  if (route.id.startsWith('internet/cellular')) return details.error
    ? errorPage('蜂窝网络',details.error) : cellularSettings(details.data,route);
  if (route.base==='internet/wired'||route.base==='internet/wired/setup') return wiredUi.page(details,data,route.base.endsWith('/setup'));
  const rawRadio = details.data?.radio || data.radio;
  const radio = servingRadio(rawRadio);
  const screen=settingsPage(
    card('上网连接',
      settingRow('有线网络','#internet/wired','ethernet-port',data.uplink?.carrier===true?'网线已接入':data.uplink?.carrier===false?'未接网线':'链路未知','DHCP、PPPoE 与静态 IP'),
      settingRow('蜂窝网络','#internet/cellular','cellular',networkLabel(rawRadio,radio) || radio.tech || '',radio.operator || '模组、SIM 与移动数据'),
      data.link_features?.repeater?settingRow('Wi-Fi 中继','#internet/repeater','wifi','可用','连接附近 Wi-Fi 上网'):null),
    card('路由策略',
      settingRow('网络备份','#internet/multiwan','wan-failover','','主备顺序与故障切换'),
      settingRow('网络聚合','#internet/aggregation','wan-aggregate','','让多条上联同时承载新连接'),
      settingRow('整机工作模式','#internet/mode','router','','路由器或有线 AP、管理地址与地址服务')),
    !routeVisible('system/usb') && !integratedProfile() && (data.link_features?.usb_tether || data.link_features?.usb_output) ? card('USB 网络接入与输出',
      data.link_features?.usb_tether?settingRow('USB 共享上网','#internet/usb/tether','usb','可用','通过已识别的 USB 手机网卡接入互联网'):null,
      data.link_features?.usb_output?settingRow('USB 对外供网','#internet/usb/output','usb','可用','把本机网络提供给连接的 USB 设备'):null):null,
    card('局域网与地址',settingRow('LAN 与 DHCP','#internet/lan','lan-dhcp','','管理地址与地址池'),
      settingRow('地址绑定与租约','#internet/lan/bindings','network','','固定设备地址与当前 DHCP 客户端'),
      settingRow('DNS','#internet/dns','dns-resolver','','上游解析服务器与局域网设备名称'),
      settingRow('IPv6','#internet/ipv6','ipv6-globe','','前缀委派与局域网地址分配')),
    card('物理端口与 VLAN',
      Object.hasOwn(portModes,data.uplink?.port_mode)?settingRow('WAN/LAN 网口','#internet/ports?from=network','ethernet-port',portModes[data.uplink.port_mode],'网口角色与链路状态'):null,
      settingRow('端口 VLAN','#internet/lan/vlan','vlan-ports','',(integratedProfile()||feature('swrt'))?'LAN 与 WAN/LAN 的标签分配':'LAN 2 与 LAN 3 的局域网标签')),
    card('IPTV 与组播',
      settingRow('IPTV 专口','#internet/iptv','iptv-screen','','运营商 VLAN 与机顶盒'),
      settingRow('局域网组播','#internet/multicast','network','','IGMP 侦听与查询器')),
    card('远程访问与安全',settingRow('防火墙','#internet/firewall','firewall-shield','','端口转发和路由器入站规则'),
      settingRow('UPnP','#internet/firewall/upnp','port-mapping','','应用自动端口映射'),
      settingRow('动态 DNS','#internet/ddns','ddns-sync','','将域名指向上联地址'),
      settingRow('WireGuard','#internet/wireguard','network','','服务端、客户端与对端管理')),
    card('加速与队列',
      settingRow('硬件加速','#internet/acceleration','hardware-accel','',routeVisible('internet/acceleration/qos')?'流量卸载与智能网络中心':'软件与硬件流卸载'),
      settingRow('队列管理','#internet/sqm','sliders-horizontal','',routeVisible('internet/acceleration/qos')?'智能网络调度、带宽整形与排队延迟':'带宽整形与排队延迟'),
      settingRow('网络诊断','#internet/diagnostics','activity','','默认出口与连通性检测')));
  screen.classList.add('network-index','settings-directory');
  screen.firstElementChild.classList.add('uplink-directory');
  return screen;
}

function disclosure(title, content, load) {
  const row = el('details',{class:'cellular-section'},el('summary',{},el('span',{},title)),content);
  if (load) {
    const firstOpen = () => { if (row.open) { row.removeEventListener('toggle',firstOpen); load(); } };
    row.addEventListener('toggle',firstOpen);
  }
  return row;
}

const modemFeatures=({modem,profile,capabilities})=>modem?{quota:capabilities?.quota,dial:!!profile,signal:true,locks:capabilities?.lockBand||capabilities?.lockCell,neighbors:capabilities?.neighbors,sms:capabilities?.sms,at:capabilities?.at}:{};
function cellularSettings(details, route) {
  const {modem,modems,profile,capabilities,radio} = details;
  const signaling=supports('signaling_status')?card(null,settingRow('信令解析','#internet/cellular/signaling','activity','','设备状态、记录与离线查看')):null;
  const management = supports('modem_flash_status') ? card('模组维护',
    settingRow('Modem 刷入','#internet/cellular/modem','hard-drive','','本地刷入 Modem 和 DSP')) : null;
  const mobile = supports('mobile_network_status') ? card('上网设置',
    settingRow('移动网络与APN','#internet/cellular/mobile-network','cellular','','驻网策略、APN、拨号协议与飞行模式')) : null;
  if (!modem) return settingsPage(card('蜂窝网络',hint('未读到可用的蜂窝模组。')),mobile,management,signaling);
  selectedModem = modem;
  const context = {value:details};
  const action = route.base.split('/')[2];
  const supported=modemFeatures(details);
  const shortcut = isCellShortcut(route);
  const fromServing = route.params.get('source')==='serving' && route.parent==='internet/cellular/signal';
  if (shortcut && (modem !== route.params.get('modem') || !capabilities?.lockCell))
    return settingsPage(card('锁小区',hint('当前模组无法锁定所选小区。')));
  if (action && !supported[action]) return settingsPage(card(route.title,hint('当前模组暂不支持此功能。')));
  if (action === 'dial') {
    const form = modemProfile(profile);
    const screen = settingsPage(card('移动数据',form),card(null,form.connectionActions));
    if (feature('swrt') && capabilities.networkMode && supports('panel_read')) {
      screen.append(radioPreference(modem));
    }
    screen.updateCellular = fresh => {
      if (fresh.modem !== modem) throw new Error('当前模组已变化，请重新打开蜂窝网络。');
      form.updateProfile(fresh.profile);
    };
    return screen;
  }
  if (action==='quota') return quotaPage(details.quota,{call,apply,outlet,confirm});
  if (action==='signal') return cellularSignal(details,{call,apply,confirm,runPanel,readLockState,findLockCell});
  if (action==='locks') return lockTools(context,capabilities,shortcut ? route.params.get('cell') : null,fromServing);
  if (action==='at') return atPage(modem,capabilities.configure);
  if (action) {
    if(action==='sms'){
      const screen=smsPage(modem,profile?.section || capabilities.smsSection,capabilities,route,{outlet,apply,confirm,panelRead,runPanel,call,fail,notify,syncSmsHeading,draftsByModem:smsDrafts,selections:smsSelections});
      screen.updateCellular=fresh=>{if(fresh.modem!==modem)throw new Error('当前模组已变化，请重新打开短信。');};
      return screen;
    }
    const tool = neighborTools(context);
    const screen = settingsPage(card(null,openTool(tool)));
    for (const hook of ['updateCellular','refreshCurrent','setThread']) if (tool[hook]) screen[hook] = tool[hook];
    return screen;
  }
  const content = settingsPage();
  content.classList.add('settings-directory','cellular-directory');
  if (modems?.length > 1) {
    const picker = select('modem',Object.fromEntries(modems.map(x=>[x.id,x.model || x.id])),modem);
    picker.addEventListener('change', () => { selectedModem = picker.value; void render(true); });
    const source=card('当前模组',el('form',{class:'settings-form'},field('模组',picker)));source.classList.add('directory-wide');content.append(source);
  }
  const signal = servingRadio(radio);
  content.append(...[
    mobile,signaling,
    profile && !integratedProfile() ? card('上网设置',settingRow('数据连接','#internet/cellular/dial','globe',profile.apn || '自动 APN','APN、IP 类型与拨号')) : null,
    supported.quota ? card('流量管理',settingRow('流量限额','#internet/cellular/quota','data-quota','','日限额与月限额')) : null,
    card('信号与小区',
      settingRow('信号与服务小区','#internet/cellular/signal','signal',signal.cell?.band || '',capabilities?.neighbors?'服务小区、邻区与 SIM 签约':'服务小区、载波聚合与 SIM 签约'),
      capabilities?.lockBand || capabilities?.lockCell ? settingRow('锁频与锁小区','#internet/cellular/locks','sliders-horizontal','','根据服务小区或邻区选择锁定目标') : null),
    capabilities?.sms ? card('通信',
      settingRow('短信','#internet/cellular/sms','sms','',capabilities.smsSend&&(profile?.section||capabilities.smsSection)?'收件箱与发件箱':'收件箱')) : null,
    capabilities?.at ? card('高级模组工具',
      supports('panel_read')&&supports('panel_control')?settingRow('AT 指令','#internet/cellular/at','terminal','','自定义查询与模组指令'):null) : null,
    management].filter(Boolean));
  return content;
}

const wiredUi=wiredPages({getSnapshot:()=>snapshot,setSnapshot:value=>{snapshot=value;},portModes,roleName,linkState,outlet,apply,call,configure,editableDraft,acceptDraft,render,confirm,luci});

function modemProfile(profile) {
  const section = profile.section;
  let revision=profile.revision,canApply=profile.can_apply===true;
  const apn = el('input',{name:'apn',value:profile.apn || '',maxlength:100,placeholder:'自动获取'});
  const pdp = select('pdp',{ip:'IPv4',ipv6:'IPv6',ipv4v6:'IPv4 / IPv6'},profile.pdp || 'ipv4v6');
  const status = outlet();
  const form = el('form',{class:'settings-form'},formSection('接入点','APN 留空时使用自动配置。应用可能短时断开蜂窝连接。',field('APN',apn),field('IP 类型',pdp)));
  const dial=feature('swrt')&&typeof profile.dial_enabled==='boolean'?el('input',{type:'checkbox',name:'dial_enabled',checked:profile.dial_enabled}):null;
  if(dial)form.append(el('label',{class:'check-label'},dial,'启用 QModem 自动拨号'));
  const save = button('应用',()=>{}, {primary:true,submit:true});
  const actions = el('div',{class:'form-buttons'},save);
  const connectionActions=el('div',{class:'form-buttons'});
  const connectionStatus=outlet();
  for (const [action,label] of [['connect','连接'],['redial','重新拨号'],['disconnect','断开']]) {
    const control = button(label,async () => {
      if (!await confirm(label,'会影响当前蜂窝连接。',label)) return;
      apply(control,connectionStatus,async () => {
        await call('modem_action',{section,action});
        connectionStatus.textContent = 'QModem 已接受请求，连接状态可在概览查看。';
      });
    },{danger:action==='disconnect'});
    control.disabled=!supports('modem_action');
    connectionActions.append(control);
  }
  form.append(actions,status);
  form.connectionActions=el('section',{class:'action-section','data-operation':'apn:'+section},el('h3',{},'连接操作'),hint('连接和重拨会影响当前蜂窝连接。'),connectionActions,connectionStatus);
  editableDraft(form,status,'apn:'+section,revision);
  form.refreshAvailability=()=>{save.disabled=!canApply||!revision||hasDraftConflict(form)||!!save.dataset.pending;};
  form.updateProfile=fresh=>{
    canApply=fresh?.section===section&&fresh.can_apply===true;
    if(fresh?.section===section){
      revision=fresh.revision;
      rebaseDraft(form,{apn:fresh.apn || '',pdp:fresh.pdp || 'ipv4v6',...(dial?{dial_enabled:fresh.dial_enabled}:{})},revision);
    }
    form.refreshAvailability();
  };
  form.refreshAvailability();
  form.addEventListener('submit', event => {
    event.preventDefault();
    if(save.disabled)return;
    apply(save,status,async () => {
      if(dial&&!await confirm('更新拨号设置','QModem 将重新应用拨号设置，当前蜂窝连接可能中断。','确认应用'))return;
      if(dial)dial.disabled=true;
      apn.disabled = pdp.disabled = true;
      try {
        const submitted = {section,apn:apn.value.trim(),pdp:pdp.value,...(dial?{dial_enabled:dial.checked}:{})};
        if(await configure('modem_profile',submitted,revision,status)) {
          const fresh=(await call('cellular',{modem:section})).profile;
          if(fresh?.section!==section||fresh.apn!==submitted.apn||fresh.pdp!==submitted.pdp||dial&&fresh.dial_enabled!==submitted.dial_enabled||!fresh.revision){
            status.textContent='拨号配置回读与提交内容不一致，请重新读取。';return;
          }
          revision=fresh.revision;apn.value=fresh.apn;acceptDraft(form,revision);
        }
      } finally { if(dial)dial.disabled=false;apn.disabled = pdp.disabled = false; }
    });
  });
  return form;
}

function radioPreference(modem) {
  const status=outlet(), body=el('div',{class:'settings-form','data-operation':'rat:'+modem});
  const refresh=button('读取驻网策略',()=>apply(refresh,status,async()=>{
    const state=await panelJob(await panelRead('network_mode_status',{modem}));
    if(state?.modem!==modem || !state.label)throw new Error('无法确认当前模组的驻网策略。');
    body.replaceChildren(hint('当前策略 · '+state.label),refresh,status);
    if(!state.writable || !state.revision || !state.options?.length || !supports('panel_control'))return;
    const rat=select('rat',Object.fromEntries(state.options.map(o=>[o.mode,o.label])),state.mode);
    const save=button('应用驻网策略',()=>apply(save,status,async()=>{
      if(!rat.value || rat.value===state.mode)return;
      const request={modem,mode:rat.value,revision:state.revision};
      if(!await confirm('切换到'+rat.selectedOptions[0].textContent,'蜂窝网络可能暂时断开。','继续'))return;
      const pre=await runPanel('network_mode_prepare',request);
      if(!pre?.confirmation || pre.revision!==request.revision)throw new Error('模组状态已变化，请重新读取。');
      body.replaceChildren(refresh,status);
      const result=await runPanel('network_mode_execute',{...request,confirmation:pre.confirmation});
      if(result?.verified!==true || result.modem!==modem || result.mode!==request.mode)throw new Error('未确认驻网策略，请重新读取。');
      body.prepend(hint('当前策略 · '+result.label));
    }),{primary:true});
    body.replaceChildren(hint('当前策略 · '+state.label),field('驻网策略',rat),el('div',{class:'form-buttons'},save,refresh),status);
  }));
  body.append(refresh,status);
  return card('驻网策略',body);
}

async function runPanel(method, args) {
  const receipt = await panelControl(method,args);
  if (!receipt?.job && ['configure','at_execute'].includes(method)) return receipt;
  return panelJob(receipt, integratedProfile() && method==='lock_execute' ? 315000 : undefined);
}

async function readLockState(modem, force) {
  // A sampler may briefly own the shared AT port. Reads can wait and retry.
  for (let attempt = 0; ; attempt++) {
    try {
      return await panelJob(await panelRead('lock_status',{modem,force}));
    } catch (error) {
      if (attempt === 3 || !['AT_BUSY','SYSTEM_BUSY','LOCK_BUSY'].includes(error.code)) throw error;
      await new Promise(resolve=>setTimeout(resolve,650*(attempt+1)));
    }
  }
}

function findLockCell(radio,key,fromServing) {
  if(!fromServing)return findNeighbor(radio,key);
  return !radio?.stale && Array.isArray(radio?.serving)
    ?radio.serving.find(cell=>cell && !cell.stale && cell.role!=='neighbor' && neighborKey(cell)===key):null;
}

function lockSchedule(modem,context,capabilities) {
  const list=el('div'), editor=el('div'), status=outlet(), last=hint('');
  const week=[...'一二三四五六日'];
  const add=button('添加定时',()=>edit(),{primary:true});
  const toolbar=el('div',{class:'plan-row'},el('div',{},el('strong',{},'定时任务'),hint('按设备本地时间执行，错过不补执行。')),add);
  const card=el('div',{class:'group lock-plan'},toolbar,list,editor,last,status);
  const node=lockSection('定时锁定',card);
  node.hidden=true;
  let rules=[],state;
  const repeat=days=>({'1234567':'每天','12345':'周一至周五','67':'周末'}[days] || '周'+[...days].map(d=>week[Number(d)-1]).join('、'));
  const describe=op=>op.mode==='automatic'?'恢复自动选网':
    (op.rat==='NR_NSA'?'5G NSA':ratNames[op.rat] || op.rat)+(op.mode==='band'?' 锁频 · ':' 锁小区 · ')+
    op.entries.map(e=>op.mode==='band'?bandLabel(op.rat,e.band):
      'PCI '+e.pci+' · '+e.arfcn+(e.band?' · '+bandLabel(op.rat,e.band):'')).join(' / ');
  const title=r=>r.time+' · '+repeat(r.days)+' · '+describe(r.operation);
  function save(control,next,summary) {
    const previous=rules;
    if(!node.isConnected || !feature('lock_schedule') || !supports('panel_control'))return;
    if(next.length>16) {status.textContent='最多保存 16 条任务，恢复自动选网也占一条。';return;}
    for(const [i,r] of next.entries()) {
      if(r.enabled && next.slice(0,i).some(a=>a.enabled && a.time===r.time && [...a.days].some(d=>r.days.includes(d)))) {
        status.textContent=r.time+' 已有任务在同一天执行，请调整时间或重复日期。';return;
      }
    }
    apply(control,status,async()=>{
      if(!await confirm('确认修改定时锁定',summary+'。保存不会立即改变网络。'+(feature('swrt')?'执行时可能短暂断网，拨号仍由 QModem 管理。':'执行时会重新拨号，')+'目标不可用时可能持续断网。','确认保存',false,status)) return;
      const same=(a,b)=>a===b || (a && b && typeof a==='object' && typeof b==='object' &&
        Array.isArray(a)===Array.isArray(b) && Object.keys(a).length===Object.keys(b).length &&
        Object.keys(a).every(k=>Object.hasOwn(b,k) && same(a[k],b[k])));
      const before=await readLockState(modem,true);
      if(!control.isConnected || before?.errors?.length || before?.stale || previous!==rules || !same(before.lockSchedule,previous))
        throw new Error('定时配置已经变化，请重新读取后再保存。');
      const receipt=await panelControl('lock_schedule_save',{modem,previous,rules:next});
      if(receipt?.job) await panelJob(receipt);
      const after=await readLockState(modem,true);
      if(after?.errors?.length || after?.stale || !same(after.lockSchedule,next)) throw new Error('未确认保存结果，请重新读取，不要重复提交。');
      render(after.lockSchedule);
      status.textContent='已保存，当前网络保持不变。';
    });
  }
  function close() {
    editor.replaceChildren();toolbar.hidden=list.hidden=false;status.textContent='';
  }
  function edit(i=-1) {
    const rule=rules[i], op=rule?.operation;
    const options={};
    for(const [mode,rows,allowed] of [['band',state.bandGroups||state.groups,capabilities.lockBand],['cell',state.groups,capabilities.lockCell]]) {
      if(allowed) for(const rat of ['NR','LTE','NR_NSA']) {
        if(Number.isInteger(rows?.[rat]?.mode) && !(mode==='cell' && rat==='NR_NSA'))
          options[mode+'-'+rat]=(rat==='NR_NSA'?'5G NSA':ratNames[rat])+(mode==='band'?' 锁频':' 锁小区');
      }
    }
    options.automatic='恢复自动选网';
    const initial=op?(op.mode==='automatic'?'automatic':op.mode+'-'+op.rat):Object.keys(options)[0];
    if(!options[initial]) {status.textContent='当前设备未返回此目标的能力，请重新读取。';return;}
    const action=select('action',options,initial);
    const target=el('div',{class:'plan-target'});
    const clock=el('input',{type:'time',required:true,value:rule?.time || '22:00'});
    const end=el('input',{type:'time',required:true,value:'07:00'});
    const restore=select('restore',{off:'不自动恢复',on:'指定恢复时间'},'off');
    const endRow=field('恢复时间',end), restoreRow=field('自动恢复',restore);
    const note=hint('');
    const preset=select('repeat',{daily:'每天',weekdays:'周一至周五',weekend:'周末',custom:'自定义'},({'1234567':'daily','12345':'weekdays','67':'weekend'}[rule?.days || '1234567'] || 'custom'));
    const days=week.map((_,j)=>el('input',{type:'checkbox',checked:(rule?.days||'1234567').includes(String(j+1))}));
    const custom=el('div',{class:'plan-days',role:'group','aria-label':'每周执行日'},days.map((d,j)=>el('label',{},d,'周'+week[j])));
    const drafts=new Map();
    function update() {
      const auto=action.value==='automatic';
      restoreRow.hidden=auto || !!rule;
      endRow.hidden=restoreRow.hidden || restore.value!=='on';
      custom.hidden=preset.value!=='custom';
      note.textContent=auto?'将解除频段和小区限制，恢复自动选网。':
        endRow.hidden?'锁定后保持到下次修改。停用或删除任务不会解锁。':
        '将同时保存两条独立任务，'+(end.value<clock.value?'次日':'当天')+' '+end.value+' 解除所有频段和小区限制。';
    }
    function change() {
      const [mode,rat]=action.value.split('-');
      target.replaceChildren();
      if(rat) {
        if(!drafts.has(action.value)) {
          const group={...(mode==='band'?(state.bandGroups||state.groups):state.groups)[rat],mode:mode==='band'?3:2,entries:initial===action.value?op?.entries||[]:[]};
          const form=mode==='band'?bandLockForm(rat,group,state):cellLockForm(rat,group,state,context);
          form.querySelector('.form-buttons').remove();
          form.addEventListener('submit',e=>e.preventDefault());
          drafts.set(action.value,form);
        }
        target.append(drafts.get(action.value));
      }
      update();
    }
    action.onchange=change;
    for(const input of [clock,end,restore,preset]) input.oninput=input.onchange=update;
    const submit=button('保存定时设置',()=>{
      if(!clock.reportValidity() || (!endRow.hidden && !end.reportValidity())) return;
      const selected=preset.value==='custom'?days.map((d,j)=>d.checked?String(j+1):'').join(''):({daily:'1234567',weekdays:'12345',weekend:'67'})[preset.value];
      if(!selected) {status.textContent='请至少选择一天。';return;}
      let operation={mode:'automatic'};
      const form=target.firstElementChild;
      if(form) {
        if(!form.reportValidity()) return;
        try {operation=form.operation(false);} catch(error) {status.textContent=error.message;return;}
        if(!operation) {status.textContent='请选择频段或填写小区。';return;}
      }
      const next=rules.slice();
      const item={operation,enabled:rule?.enabled??true,time:clock.value,days:selected};
      next[rule?i:next.length]=item;
      let summary=title(item);
      if(!endRow.hidden) {
        if(end.value===clock.value){status.textContent='恢复时间不能与锁定时间相同。';return;}
        const shifted=end.value<clock.value?[...selected].map(d=>Number(d)%7+1).sort().join(''):selected;
        const reset={operation:{mode:'automatic'},enabled:true,time:end.value,days:shifted};
        next.push(reset);summary+='；'+title(reset);
      }
      save(submit,next,summary);
    },{primary:true});
    close();toolbar.hidden=list.hidden=true;
    editor.replaceChildren(el('strong',{},rule?'编辑定时任务':'添加定时任务'),
      el('div',{class:'panel-light-schedule'},field('执行操作',action),target,
        el('div',{class:'panel-light-schedule-fields'},field('执行时间',clock),field('重复',preset)),custom,
        el('div',{class:'panel-light-schedule-fields'},restoreRow,endRow),note),
      el('div',{class:'form-buttons'},button('取消',close),submit));
    change();action.focus({preventScroll:true});editor.scrollIntoView({block:'nearest'});
  }
  function render(rows) {
    rules=rows;close();add.disabled=rows.length>=16;
    list.replaceChildren(...rows.map((r,i)=>({r,i})).sort((a,b)=>a.r.time.localeCompare(b.r.time)).map(({r,i})=>{
      const toggle=el('button',{type:'button',class:'ios-switch',role:'switch','aria-label':title(r),'aria-checked':String(r.enabled),
        onclick:e=>save(e.currentTarget,rules.map(x=>x===r?{...r,enabled:!r.enabled}:x),(r.enabled?'停用 ':'启用 ')+title(r))},
        el('span',{class:'switch-track','aria-hidden':'true'},el('span')));
      return el('div',{class:'plan-row'},el('div',{class:'plan-copy'},el('strong',{},r.time),el('span',{},describe(r.operation)),hint(repeat(r.days)+(r.enabled?'':' · 已停用'))),
        el('div',{class:'form-buttons'},button('编辑',()=>edit(i)),button('删除',e=>save(e.currentTarget,rules.filter(x=>x!==r),'删除 '+title(r)),{danger:true}),toggle));
    }));
    if(rows.length) list.append(hint('停用或删除任务不会解锁。重启后按「重启后保持锁定」设置处理。'));
  }
  return {node,editing:()=>editor.childElementCount>0,update(fresh){
    state=fresh;
    node.hidden=!!state.errors?.length || !!state.stale || !feature('lock_schedule') || !supports('panel_read') || !supports('panel_control') || !Array.isArray(state.lockSchedule) ||
      state.lockSchedule.length>16 || state.lockSchedule.some(r=>typeof r?.time!=='string' ||
        typeof r.days!=='string' || typeof r.enabled!=='boolean' ||
        (r.operation?.mode!=='automatic' && (!Array.isArray(r.operation?.entries) || r.operation.entries.some(e=>!e))));
    if(node.hidden) {close();return;}
    const result=state.lockScheduleResult;
    last.textContent=result?'最近执行 · '+String(result.slot || "").replace(/ [1-7] /,' ')+' · '+result.status:'';
    last.hidden=!result;
    render(state.lockSchedule);
  }};
}

function lockTools(context, capabilities, targetKey = null, fromServing = false) {
  const modem = context.value.modem;
  const schedule=lockSchedule(modem,context,capabilities);
  const status = outlet(), settingsNotice=operationNotice();
  const retention=lockRetention();
  const groups = el('div',{class:'lock-groups'});
  const drafts=new Set();
  let loaded = false;
  let cellRat;
  let lastLockState;
  const markDraft=event=>{const form=event.target.closest('form');if(form)drafts.add(form);};
  groups.addEventListener('input',markDraft);
  groups.addEventListener('change',markDraft);
  const paint = (state,notice) => {
    const sections=[];
    if (targetKey) {
      const cell = findLockCell(context.value.radio,targetKey,fromServing);
      const reported = cell && state.groups?.[cell.rat];
      const group = Number.isInteger(reported?.mode)?reported:null;
      if (group) {
        const form=cellLockForm(cell.rat,group,state,context,cell,fromServing);
        sections.push(lockSection('锁小区',cellLockPanels([lockPanel(cell.rat,group,'cell',form)])));
      }
      status.textContent = notice || (group ? (fromServing?'已带入当前服务小区，请核对后保存。':'已带入所选邻区，请核对后保存。') : cell ? '当前模组未开放此制式的锁小区配置。' : '该小区已不在当前读数中，请返回原页面重新选择。');
    } else {
      for (const [type,available,rows] of [
        ['band',capabilities.lockBand,state.bandGroups || state.groups],
        ['cell',capabilities.lockCell,state.groups]
      ]) {
        if (!available) continue;
        const radio=servingRadio(context.value.radio);
        const preferred=type==='band' && radio.tech==='5G NSA'?'NR_NSA':'NR';
        const fiveG=(type==='band'?[preferred,preferred==='NR'?'NR_NSA':'NR']:['NR'])
          .find(rat=>Number.isInteger(rows?.[rat]?.mode));
        const items=['LTE',fiveG].filter(rat=>rat && Number.isInteger(rows?.[rat]?.mode)).map(rat=>{
          const group=rows[rat];
          return lockPanel(rat,group,type,type==='band'?bandLockForm(rat,group,state):cellLockForm(rat,group,state,context));
        });
        const content=items.length?(type==='cell'?cellLockPanels(items,cellRat || (radio.cell?.rat==='LTE'?'LTE':'NR'),rat=>{cellRat=rat;}):
          el('div',{class:'group lock-panels lock-band-panels'},items)):hint('暂未读到可验证的配置。');
        sections.push(lockSection(type==='band'?'锁频':'锁小区',content));
      }
      status.textContent = notice || state.note || (sections.length?'已读取当前锁定配置。':'模组暂未返回可编辑的锁定配置。');
    }
    groups.replaceChildren(...sections);
    loaded = true;
    lastLockState=state;
    retention.update(state);
    if (!targetKey) schedule.update(state);
    drafts.clear();
  };
  const load = async () => {
    if ((drafts.size || schedule.editing()) && !await confirm('重新读取锁定配置','尚未保存的锁频或小区修改将被丢弃。','重新读取',false,status)) {
      status.textContent='已保留修改。';return false;
    }
    const wasInert=groups.inert;
    groups.inert=true;
    try {
      paint(await readLockState(modem,loaded));
      groups.inert=false;
    } catch (error) {
      groups.inert=wasInert;
      throw error;
    }
    return true;
  };
  const read = button('刷新锁定配置',()=>apply(read,status,load),{icon:'refresh-cw'});
  const unlock = button('一键解锁',()=>apply(unlock,status,async()=>{
    const epoch=sessionEpoch;
    const wasInert=groups.inert;
    let started=false;
    read.disabled=true;
    groups.inert=true;
    try {
      const before=await readLockState(modem,true);
      let pending=unlockOperations(before,capabilities,lastLockState || before);
      if (!pending.length) {
        const note='当前频段和小区已为自动选择。';
        if ((drafts.size || schedule.editing())) status.textContent=note;
        else paint(before,note);
        return;
      }
      const warning='将清除当前模组的频段和小区锁定，恢复自动选择。操作期间蜂窝连接可能短暂中断。'+
        ((drafts.size || schedule.editing())?' 未保存的修改将丢弃。':'');
      if (!await confirm('一键解锁',warning,'确认全部解锁',false,status)) {
        status.textContent='已取消。';
        return;
      }
      // A modem-wide operation can clear the next entry too. Recheck before each write.
      const operationKey=op=>`${op.target || 'cell'}:${op.rat}`;
      for (const operation of pending) {
        const key=operationKey(operation);
        if (!pending.some(op=>operationKey(op)===key)) continue;
        if (epoch!==sessionEpoch) throw new Error('登录会话已变化。');
        const args={modem,operation};
        settingsNotice.pending();
        const prepared=await runPanel('lock_prepare',args);
        if (epoch!==sessionEpoch) throw new Error('登录会话已变化。');
        started=true;
        drafts.clear();
        const receipt=await runPanel('lock_execute',{...args,revision:prepared.revision,confirmation:prepared.confirmation});
        if (receipt?.savedVerified!==true) throw new Error('模组未确认本次解锁。');
        const after=await readLockState(modem,true);
        const remaining=unlockOperations(after,capabilities,before);
        if (remaining.some(op=>operationKey(op)===key || !pending.some(old=>operationKey(old)===operationKey(op)))) {
          throw new Error('回读的锁定状态与预期不符。');
        }
        pending=remaining;
        if (!pending.length) {
          paint(after);
          settingsNotice.success();
          started=false;
          break;
        }
      }
    } catch(error) {
      settingsNotice.clear();
      if (started) error.message='未能确认全部解锁：'+error.message+' 请刷新锁定配置后再操作。';
      throw error;
    } finally {
      groups.inert=started || wasInert;
      read.disabled=false;
    }
  }),{icon:'lock-open'});
  groups.addEventListener('submit', event => {
    event.preventDefault();
    const form = event.target;
    const control = event.submitter;
    if (!control) return;
    const result = status;
    apply(control,result,async () => {
      read.disabled = true;
      unlock.disabled = true;
      let uncertain=false;
      try {
        const clear=control.dataset.clear === 'true';
        const operation = form.operation(clear);
        if (!operation) throw new Error('请填写要保存的频段或小区参数。');
        groups.inert = true;
        const args = {modem,operation};
        const prepared = await runPanel('lock_prepare',args);
        const otherDrafts=schedule.editing() || [...drafts].some(draft=>draft!==form);
        const warning=(prepared.warning || '变更锁定配置可能短暂影响蜂窝连接。')+
          (!clear && form.replacesMultiple?' 保存后将只保留本次填写的小区。':'')+
          (otherDrafts?' 应用后将重新读取配置，其他卡片未保存的修改会被清除。':'');
        const choice=retention.choice(!clear && operation.mode!=='auto' && lastLockState);
        if (!await confirm(clear?'解除锁定':'保存锁定配置',warning,clear?'确认解锁':'保存配置',false,result,{option:choice?.label})) {
          result.textContent = '已取消。';
          return;
        }
        if(choice)args.keepAfterReboot=choice.box.checked;
        uncertain=true;
        drafts.clear();
        settingsNotice.pending();
        const receipt = await runPanel('lock_execute',{...args,revision:prepared.revision,confirmation:prepared.confirmation});
        if (receipt?.savedVerified !== true) {
          settingsNotice.show('warning','设置结果尚未确认',{detail:(receipt?.note || '模组未确认提交结果。')+' 请刷新锁定配置。'});
          return;
        }
        try { paint(await readLockState(modem,true)); }
        catch { settingsNotice.show('warning','设置已保存',{detail:'页面状态未刷新，请重试。'});return; }
        uncertain=false;
        settingsNotice.success();
        if(screen.isConnected && keyboardNavigation)read.focus({preventScroll:true});
      } catch(error) {
        settingsNotice.clear();
        if (uncertain) error.message+=' 请刷新锁定配置后再操作。';
        throw error;
      } finally {
        groups.inert=uncertain;
        read.disabled = false;
        // Repainting replaces the submit button before apply() can find its scope.
        screen.refreshAvailability();
      }
    });
  });
  const screen = settingsPage(el('div',{class:'lock-toolbar'},status,el('div',{class:'lock-toolbar-actions'},retention.node,unlock,read)),groups,schedule.node);
  screen.classList.add('lock-workspace');
  screen.dataset.operation = 'locks:'+modem;
  screen.refreshAvailability = ()=>{unlock.disabled=!loaded || groups.inert;};
  screen.refreshAvailability();
  screen.updateCellular = fresh => { if (fresh?.modem === modem) context.value = fresh; };
  screen.refreshCurrent = ()=>apply(read,status,load);
  screen.mount = ()=>{if(!loaded && !read.disabled)void screen.refreshCurrent();};
  return screen;
}

const ratNames = {LTE:'4G',NR:'5G',NR_NSA:'5G'};
const bandLabel = (rat,band) => (rat === 'LTE' ? 'B' : 'n') + band;

function lockSection(title,content) {
  return el('section',{class:'lock-type','aria-label':title},el('h2',{},title),content);
}

function cellLockPanels(items,defaultRat,onSelect) {
  const panels=el('div',{class:'lock-panels lock-cell-panels'},items);
  if (items.length<2) return el('div',{class:'group lock-cell-card'},panels);
  const controls=items.map(item=>button(ratNames[item.dataset.rat],()=>{
    choose(item);
    onSelect?.(item.dataset.rat);
  }));
  const choose=selected=>items.forEach((item,i)=>{
    item.hidden=item!==selected;
    controls[i].setAttribute('aria-pressed',String(item===selected));
  });
  choose(items.find(item=>item.dataset.rat===defaultRat) || items[0]);
  return el('div',{class:'group lock-cell-card'},el('div',{class:'lock-cell-switch',role:'group','aria-label':'锁小区制式'},controls),panels);
}

function lockPanel(rat,group,type,form) {
  const status=group.mode===0?'自动':group.mode===3?'已锁频':group.mode===2?'已锁小区':group.mode===1?'已锁信道':'状态未知';
  return el('section',{class:'lock-panel','aria-label':ratNames[rat],'data-rat':rat},
    el('header',{},el('h3',{},ratNames[rat]),el('span',{class:'lock-state','data-locked':group.mode===(type==='band'?3:2)||type==='cell'&&group.mode===1||null},status)),form);
}

function lockForm(content, operation, type, canClear, canSave = true) {
  const clear = button(type==='band'?'解锁频段':'解锁小区',()=>{},{submit:true});
  clear.dataset.clear = 'true';
  clear.formNoValidate = true;
  clear.disabled=!canClear;
  const save=button(type==='band'?'锁定频段':'锁定小区',()=>{},{submit:true,primary:true});
  save.disabled=!canSave;
  const form = el('form',{class:'settings-form'},content,
    el('div',{class:'form-buttons'},clear,save));
  form.operation = operation;
  return form;
}

function bandLockForm(rat, group, state) {
  const separate = !!state.bandGroups;
  const bands = Array.isArray(group.availableBands) ? group.availableBands
    : state.presets?.[{LTE:'LTE',NR:'NRSA',NR_NSA:'NRNSA'}[rat]];
  const current = group.mode === 3 ? (group.entries || []).map(row=>row.band) : [];
  const choices = [...new Set([...(bands || []),...current])].filter(Number.isInteger).sort((a,b)=>a-b);
  const inputs = choices.map(band => el('input',{type:'checkbox',value:band,checked:current.includes(band)}));
  return lockForm([choices.length?el('fieldset',{class:'lock-band-grid'},el('legend',{class:'sr-only'},'允许使用的频段'),
    inputs.map((input,i) => el('label',{class:'check-label lock-band-option'},input,el('span',{},bandLabel(rat,choices[i]))))):hint('模组未返回可选频段。')],
    clear => {
      const selected = inputs.filter(input=>input.checked).map(input=>Number(input.value));
      return clear || selected.length ? bandLockOperation(rat,clear ? [] : selected,separate) : null;
    },'band',group.mode === 3,choices.length>0);
}

function cellLockForm(rat, group, state, context, target = null, fromServing = false) {
  const fields=cellLockFields(rat,state);
  const current = group.mode===2 && Array.isArray(group.entries)?group.entries:[];
  const initial=target || current[0];
  const channelName=rat==='LTE'?'EARFCN':'NR-ARFCN';
  const initialChannel=initial?.channel ?? initial?.arfcn;
  const bandOptions=cellLockBands(rat,initialChannel,state);
  const input = (name,max,placeholder,value,required,readonly=false) =>
    el('input',{name,type:'number',inputmode:'numeric',min:name==='band'?1:0,max,step:1,placeholder,value,required,readonly});
  const pci = input('pci',rat==='LTE'?503:1007,'例如 128',initial?.pci ?? '',true,!!target);
  const arfcn = input('arfcn',rat==='LTE'?262143:3279165,rat==='LTE'?'例如 1650':'例如 627264',initialChannel ?? '',true,!!target);
  const bandHint=integratedProfile() && bandOptions.length>1
    ? `${bandOptions.map(value=>bandLabel(rat,value)).join(' / ')}` : rat==='LTE'?'例如 3':'例如 78';
  const band = input('band',1024,bandHint,numericCellBand(initial?.band) ?? (bandOptions.length===1?bandOptions[0]:''),fields.bandRequired || fields.scsRequired);
  const form=lockForm(el('div',{class:'lock-fields'},field('PCI',pci),field(channelName,arfcn),field('频段',band)),clear=>{
    if (clear) return {rat,mode:'auto',entries:[]};
    if (target && !findLockCell(context.value.radio,neighborKey(target),fromServing)) throw new Error('该小区已不在当前读数中。');
    return cellLockOperation(rat,{pci:pci.value,arfcn:arfcn.value,band:band.value},state,context.value.radio);
  },'cell',group.mode === 2 || group.mode === 1);
  form.replacesMultiple=current.length>1;
  return form;
}

function neighborTools(context) {
  const list = el('div',{class:'neighbor-list'});
  const status = outlet();
  const paint = radio => {
    if (radio?.stale || radio?.neighborState?.stale || radio?.neighborState?.status === 'stale') {
      list.replaceChildren(hint('邻区数据已过期，等待更新。')); return;
    }
    const rows = (radio?.neighbors || []).filter(cell=>cell.stale !== true);
    list.replaceChildren(...rows.map(cell => el('section',{class:'neighbor-row'},
      el('h3',{},[cellBandLabel(cell,radio),'PCI '+labelValue(cell.pci),cell.channel ?? cell.arfcn].filter(v=>v != null && v !== '').join(' · ')),
      statusList([['RSRP',labelValue(cell.rsrp,' dBm')],['RSRQ',labelValue(cell.rsrq,' dB')],
        ...(Number.isFinite(cell.sinr)?[['SINR',labelValue(cell.sinr,' dB')]]:[]),['RSSI',labelValue(cell.rssi,' dBm')]],true))));
    if (!rows.length) {
      const state = radio?.neighborState?.status;
      list.append(hint(state === 'unsupported' ? '当前模组未开放邻区读取。'
        : state === 'pending' || radio?.pending ? '正在采集邻区…'
        : ({disabled:'NR 邻区测量未开启。',unparsed:'暂未识别模组返回的邻区格式。',error:'邻区查询失败。'})[state] || '当前未报告邻区。'));
    }
  };
  paint(context.value.radio);
  const read = button('刷新邻区',()=>apply(read,status,async () => {
    const modem = context.value.modem;
    await runPanel('refresh',{modem});
    const details = await call('cellular',{modem});
    if (details.modem !== modem) throw new Error('当前模组已变化，请重新打开蜂窝设置。');
    context.value = details;
    paint(details.radio);
    status.textContent = details.radio?.pending ? '已请求更新，正在采集。' : '已读取邻区状态。';
  }));
  const tool = disclosure('邻区',el('div',{class:'cellular-body'},el('div',{class:'cellular-actions'},read,status),list));
  tool.updateCellular = details => { context.value = details; paint(details.radio); };
  return tool;
}

const modemAtPresets=[['常用查询',[
  ['测试 AT 通道','AT'],['模组识别信息','ATI'],['信号强度','AT+CSQ'],
  ['LTE 注册状态','AT+CEREG?'],['当前运营商','AT+COPS?']
]]];

function atPresetPicker(cmd,integrated,configurable) {
  const groups=modemAtPresets;
  const title='选择预设指令';
  const presets=el('select',{hidden:true,'aria-label':title,'data-trigger-label':title,
    'data-picker-kind':'at-command','data-picker-align':'end',
    'data-search-placeholder':'搜索名称或 AT 指令'},groups.map(([label,entries])=>
    el('optgroup',{label},entries.map(([name,command,description])=>
      el('option',{value:command,'data-description':description || command,
        'data-focus-on-select':null},name)))));
  presets.selectedIndex=-1;
  cmd.addEventListener('input',()=>{
    const value=cmd.value.trim().toUpperCase();
    presets.value=value;
  });
  presets.addEventListener('change',()=>{
    cmd.value=presets.value;
  });
  return presets;
}

function atPage(modem, configurable) {
  const integrated=integratedProfile();
  const cmd = el('input',{id:'manual-at-command',name:'command',required:true,maxlength:192,placeholder:'例如 AT+CSQ',
    autocomplete:'off',spellcheck:'false',autocapitalize:'off'});
  const presets=atPresetPicker(cmd,integrated,configurable);
  const status = outlet();
  status.classList.add('at-command-status');
  const modeStatus = outlet();
  const modeLabel=el('strong',{role:'status','aria-live':'polite'},'正在读取权限…');
  const lockGlyph=icon('lock');
  const lockSymbol=el('span',{class:'setting-symbol','data-glyph':'lock'},lockGlyph);
  const output = el('pre',{class:'at-response',tabindex:0,'aria-label':'模组返回'});
  const result = el('div',{hidden:true},output);
  const animateResult = foldMotion(result);
  const control = button('发送 AT 指令',()=>{}, {submit:true,primary:true});
  const toggle = button('允许配置型 AT',()=>apply(toggle,modeStatus,async () => {
    const settings = await panelRead('settings');
    const enabled = settings.allowUnsafeAt !== true;
    if (!await confirm(enabled ? '启用配置型 AT' : '关闭配置型 AT',
      enabled ? (integratedProfile()?'此权限仅在本次登录中生效。配置型指令可能中断蜂窝连接，每条指令都需要确认。':'此权限也会应用到网络面板。配置型指令可能改变模组设置或断开连接，每条指令仍需确认。')
        : '网络面板将恢复只读 AT 权限。',enabled ? '启用' : '关闭')) {
      modeStatus.textContent = '已取消。'; return;
    }
    await runPanel('configure',{enabled});
    await showMode();
  }));
  const initNotice = el('div',{class:'at-init-banner',role:'status','aria-live':'polite',hidden:true});
  let initTimer = 0, atDisposed = false;
  async function showMode() {
    const settings = await panelRead('settings');
    if (atDisposed) return;
    toggle.textContent = settings.allowUnsafeAt ? '关闭配置型 AT' : '允许配置型 AT';
    modeLabel.textContent = settings.allowUnsafeAt ? '配置型 AT 已启用。' : '已启用只读 AT 查询。';
    const lockIcon=settings.allowUnsafeAt ? 'lock-open' : 'lock';
    lockSymbol.dataset.glyph=lockIcon;
    lockGlyph.className='icon glyph-'+lockIcon;
    clearTimeout(initTimer);
    if (settings.initializing) {
      initNotice.hidden = false;
      initNotice.dataset.state = 'initializing';
      initNotice.textContent = '5G 模组正在初始化（路由器刚启动或模组重连后约需 1～2 分钟就绪），请稍候再发送 AT 指令…';
      initTimer = setTimeout(() => { if (!atDisposed) void showMode().catch(() => {}); }, 4000);
    } else if (initNotice.dataset.state === 'initializing') {
      initNotice.dataset.state = 'ready';
      initNotice.textContent = '5G 模组初始化已完成，现在可以正常发送 AT 指令。';
    } else {
      initNotice.hidden = true;
    }
  }
  const form = el('form',{class:'settings-form at-command-form'},initNotice,
    el('div',{class:'at-command-field'},el('label',{for:cmd.id},'自定义 AT 指令'),
      el('div',{class:'at-command-entry'},cmd,presets)),
    hint('选中的预设指令可以编辑。发送配置型指令时需要再次确认。'),
    el('div',{class:'form-buttons at-submit'},status,control),result);
  const permission = configurable ? card('配置型 AT 权限',
    el('div',{class:'at-permission'},
      el('div',{class:'at-permission-row'},lockSymbol,
        el('div',{class:'at-permission-copy'},modeLabel,
          el('small',{},integrated?'权限在退出登录后清除。':'此权限同时作用于网络面板。')),toggle),
      modeStatus)) : null;
  const screen = settingsPage(card('AT 查询',form),permission);
  screen.dataset.operation = 'at:'+modem;
  form.addEventListener('submit', event => {
    event.preventDefault();
    const task=apply(control,status,async () => {
      status.textContent = '正在准备 AT 指令…';
      const command = cmd.value.trim();
      const args = {modem,command};
      const prepared = await panelControl('at_prepare',args);
      if (prepared.readOnly !== true && !await confirm(prepared.repairImei ? '修复 IMEI' : '发送配置型 AT',
        (prepared.warning || '此命令可能影响当前蜂窝连接。')+' '+command,'发送指令',false,status)) {
        status.textContent = '已取消。'; return;
      }
      status.textContent = '正在发送 AT 指令…';
      const data = await runPanel('at_execute',{...args,confirmation:prepared.confirmation});
      const response = data.response || '模组未返回内容。';
      if (output.textContent !== response || !animateResult.isOpen()) {
        animateResult(true,{update:()=>{output.textContent=response;}});
      }
      status.textContent = '指令已执行。';
    });
    if (task) {
      presets.disabled=true;
      void task.finally(()=>{presets.disabled=false;});
    }
  });
  screen.dispose = () => {
    atDisposed = true;
    clearTimeout(initTimer);
    animateResult.finish();
  };
  if (configurable) {
    screen.mount = () => {
      atDisposed = false;
      void showMode().catch(err=>{
        modeStatus.textContent = err.message;
        fail(err);
      });
    };
    screen.refreshCurrent = ()=>apply(toggle,modeStatus,showMode);
  }
  return screen;
}

const wirelessUi=wirelessPages({routerUi,errorPage,luci,bandLabels,wirelessState,outlet,apply,runPanel,panelRead,confirm,call,editableDraft,acceptDraft,configure,getSnapshot:()=>snapshot,security});
function routerModeRequired(){return settingsPage(card('由上游路由器管理',hint('有线接入点不向客户端提供这项路由服务。主 Wi-Fi 和本机蜂窝仍可在 Sios 中管理。'),settingRow('查看整机工作模式','#internet/mode','router')));}
function wifi(data,details,route){return data.wan?.access_point && route.base==='wifi/guest' ? routerModeRequired() : wirelessUi.page(data,details,route);}

function linkState(value) { return value === true ? '已连接' : value === false ? '未连接' : '状态未知'; }
function wirelessState(value) { return value === true ? '运行中' : value === false ? '未运行' : '状态未知'; }

function physicalPortReadings(data) {
  const ports = Array.isArray(data?.lan?.ports) ? data.lan.ports : [];
  return el('div',{class:'port-readings'},ports.length ? el('div',{class:'port-grid'},ports.map(port=>{
    const active = port.carrier;
    const shared = configurablePort(data,port);
    const configured = data.uplink?.port_mode;
    const role = data.uplink?.role;
    const title = shared ? '可配置网口' : port.label || port.name;
    const note = !shared ? (port.iptv?'IPTV 专口':port.lan_vlan?'端口 VLAN':null) : configured === 'auto'
      ? '自动识别'+(['wan','lan'].includes(role) ? ' · '+role.toUpperCase() : ' · 待识别')
      : ['wan','lan'].includes(configured) ? '已设置 '+configured.toUpperCase()+
        (role && role !== configured ? ' · 运行角色待确认' : '') : '模式未知';
    const link = active===true?'已接入'+(port.speedMbps?' · '+port.speedMbps+' Mbps':''):active===false?'未接入':'状态未知';
    return el('div',{class:'port'+(active === true ? ' connected':'')},icon('ethernet-port'),
      el('strong',{},title),el('span',{class:'muted port-state'},[note,link].filter(Boolean).join(' · ')));
  })) : hint('暂未读到物理网口状态。'));
}

const devices=(data,details,route)=>route.base==='devices/dhcp'?routerUi.page('lan',details,route):data.wan?.access_point && ['devices/access','devices/paused'].includes(route.base) ? routerModeRequired() : devicesUi.page(data,details,route);

function system(data,details,route){
  if (route.base==='system/software') return softwarePage({call,confirm});
  if (route.base==='system/plugins') return pluginDirectory(details,call);
  if (route.base==='system/plugin') return pluginPage(details,route,{call,confirm});
  if (route.base==='system/plugin-services') return pluginServicesPage(details,{call,confirm});
  if (route.base === 'system/notifications') return notifyUi.settingsScreen(details);
  if (route.base === 'system/debug') return wirelessUi.debugPage(details);
  if (route.base === 'system/usb') return hardwarePage('usb', details, call);
  if (route.base === 'system/buttons') return hardwarePage('buttons', details, call);
  if (route.base === 'system/reboot') return rebootSchedulePage(details, call);
  if (route.base === 'system/lights') return hardwarePage('lights', details, call);
  if(route.base==='system/account')return details?.data?accountPage(details.data,{call,apply,outlet,endSession,logout}):errorPage('管理账号',details?.error||'暂时无法读取管理账号。');
  if(route.base==='system/guide'){
    return guidePage(data,{call,apply,confirm,outlet,configure,logout,endSession,reload:()=>render(true)});
  }
  if(route.base==='system/backup')return details?.data?backupPage(details.data,{call,apply,outlet,confirm,configure,setTheme}):errorPage('配置备份',details?.error||'备份服务暂不可用。');
  return systemUi.page(data,details,route);
}

import {headerBattery,powerPath} from './battery.js';
import {portableView,preparePortable} from './portable.js';
const views = {overview,internet,wifi,devices,system};

function syncSmsHeading(){
  const route=routeInfo(location.hash);
  pageKey=route.id;
  const screen=activeView?.firstElementChild;
  if(screen)screen.viewKey=route.id;
  if(layout)showHeading(route);
}

function key() {
  return routeInfo(location.hash).id;
}
function updateReadings(data,route) {
  snapshot = data;
  if (supports('notifications_status')) notifyUi.ingestOverview(data);
  lastReading = Date.now();
  readingError = '';
  showFreshness(null,route);
}

async function refreshReadings(manual = false) {
  if (!hasSession() || busy || layout?.hasAttribute('data-navigating')) return;
  if(clientAddressRefresh && routeInfo(pageKey).base==='devices/client')return;
  if (!pageKey || manual && activeView.firstElementChild?.loadFailed) { await render(true); return; }
  const token = generation;
  const route = routeInfo(pageKey);
  const screen = activeView.firstElementChild;
  if(screen?.readFirmware){
    if(manual)try{if(await screen.readFirmware()&&screen.isConnected)notify('状态已更新，未保存的内容已保留。');}
    catch(error){if(screen.isConnected){fail(error);if(error.code!=='session')showFreshness(error);}}
    return;
  }
  if(route.base==='system/agent'){if(manual)await screen?.refreshCurrent?.();return;}
  if(route.base==='system/logs'){if(manual)await screen?.refreshCurrent?.();return;}
  if (!screen || screen.loadFailed || (screen.updateAddressRecords && !manual)) return;
  const request = ++readingRequest;
  if(manual&&route.base==='devices/client')clientAddressRefresh=request;
  try {
    if(!manual && integratedProfile() && route.base==='devices' && screen.updateOverview){
      const lan=await call('overview',{clients_only:'1'});
      if(token===generation&&request===readingRequest&&screen.isConnected&&hasSession()&&!busy){
        const current=lan.lan||lan;
        if(snapshot?.lan)snapshot.lan.devices=current.devices;
        screen.updateOverview({lan:current});
        lastReading=Date.now();readingError='';showFreshness();
      }
      return;
    }
    if(screen.updateDiagnosis){
      if(!manual)return;
      const [fresh,tools]=await Promise.all([call('overview'),call('diagnostics')]);
      if(token!==generation||request!==readingRequest||!screen.isConnected||busy)return;
      screen.updateDiagnosis(fresh,tools);updateReadings(fresh,route);notify('线路状态已更新。');return;
    }
    if(screen.updateAddressRecords){
      const latest=await call('lan');
      if(token===generation&&request===readingRequest&&screen.isConnected){screen.updateAddressRecords(latest);lastReading=Date.now();readingError='';showFreshness();notify('地址记录已更新。');}
      return;
    }
    if(manualRead(route)){
      if(manual)await render(true);
      return;
    }
    const method = route.base==='internet/multiwan'||!manual&&['devices/client','system/about'].includes(route.base) ? '' : detailMethod(route);
    let detailError = '';
    const [data,details] = await Promise.all([
      call('overview'),method ? readRouteDetails(route,method,route.base==='devices/client'?{device_names:'1'}:method === 'cellular' ? {modem:routeModem(route)} : {}).catch(error=>{
        if (!['devices/client','system/about'].includes(route.base) || error.code === 'session') throw error;
        detailError = error.message;
        return null;
      }) : null
    ]);
    if (token !== generation || request !== readingRequest || !hasSession() || layout?.hasAttribute('data-navigating') || busy) return;
    updateReadings(data);
    if(route.id === 'overview')pageConnection.textContent=uplinkSummary(data);
    let refreshed = true;
    if (screen.updateOverview) screen.updateOverview(data,details,detailError);
    else if (screen.refreshDirectory) screen.refreshDirectory(views[route.tab](data,{data:details},route));
    else if (route.tab === 'overview' || route.tab === 'devices' || route.id === 'system/about') {
      pageConnection.textContent = uplinkSummary(data);
      const next = portableView(route,{data:details,error:detailError},data,{})||views[route.tab](data,{data:details,error:detailError},route);
      const preserved = !manual && route.base === 'system/about'
        ? new Set([screen.querySelector('.about-device-identity')]) : null;
      patchReadings(screen,next,preserved);
    } else if (route.base==='internet/wired'||route.base==='internet/wired/setup') {
      if (screen.updateWired) refreshed = await screen.updateWired(details,manual);
    } else if (route.base === 'internet/ports') {
      if(screen.updatePort)refreshed=await screen.updatePort(data.uplink||{},data.config_revision,manual,details);
    }
    else if (route.id === 'internet') patchReadings(screen,portableView(route,{},data,{})||internet(data,{},route));
    else if (route.id === 'internet/cellular') {
      const next = cellularSettings(details,route);
      if (!screen.querySelector('form')) patchReadings(screen,next);
      else {
        for (const [index,node] of [...screen.children].entries())
          if (!node.querySelector('form') && next.children[index]) patchReadings(node,next.children[index]);
      }
    }
    else if (route.id === 'system') patchReadings(screen,portableView(route,{data:details},data,{})||system(data,{data:details},route));
    if (screen?.updateCellular) screen.updateCellular(details);
    if (screen.updateIpv6) screen.updateIpv6(details?.live);
    if (screen.updateMultiwan) screen.updateMultiwan(data.wan?.ipv4_failover);
    if (route.base === 'system/debug') screen.updateDebug?.(details);
    if (route.tab === 'wifi' && screen.updateWireless) refreshed = await screen.updateWireless(details,manual,data);
    if (manual && screen.refreshCurrent) refreshed = await screen.refreshCurrent() !== false;
    if (token !== generation || request !== readingRequest || !hasSession()) return;
    if (manual && refreshed !== false) notify(detailError||'状态已更新，未保存的内容已保留。');
  } catch (err) {
    if (token === generation && request === readingRequest) {
      if(route.base==='devices' && screen.isConnected){
        if(snapshot?.lan)snapshot.lan.devices=null;
        screen.updateOverview?.({lan:null});
      }
      fail(err);
      if (err.code !== 'session') showFreshness(err);
    }
  } finally { if(clientAddressRefresh===request)clientAddressRefresh=0; }
}

function headerMenu(kind,label,glyph,items) {
  let expanded=false,animation=0;
  const close = (focus=true,immediate=false) => {
    if(!expanded && !(immediate && menu.open))return;
    expanded=false;summary.setAttribute('aria-expanded','false');body.inert=true;
    if(focus)summary.focus({preventScroll:true});
    const current=++animation;
    if(immediate){animate.cancel();menu.open=false;return;}
    animate(false,()=>{if(current===animation&&!expanded)menu.open=false;});
  };
  const bodyId = 'header-'+kind;
  const summary = el('summary',{class:'menu-trigger header-tool','aria-label':label,'aria-controls':bodyId},glyph);
  const menu = el('details',{class:'header-menu '+kind,onkeydown:event=>{
    if (event.key === 'Escape' && expanded) {
      event.preventDefault();
      close();
    }
  },onfocusout:event=>{
    if (event.relatedTarget && !menu.contains(event.relatedTarget)) close(false);
  }},summary,el('div',{class:'menu-body header-surface',id:bodyId,inert:true},items(close)));
  const body=menu.querySelector('.menu-body'),animate=surfaceMotion(body,'popover');
  summary.setAttribute('aria-expanded','false');
  summary.addEventListener('click',event=>{
    event.preventDefault();
    if(expanded){close();return;}
    animation++;expanded=true;menu.open=true;body.inert=false;
    summary.setAttribute('aria-expanded','true');summary.focus({preventScroll:true});animate(true);
  });
  menu.close=close;
  return menu;
}

function panelMenu() {
  return headerMenu('panel-menu','面板菜单',icon('settings'),close=>[
    button('刷新状态',()=>{ close(); void refreshReadings(true); },{icon:'refresh-cw'}),
    button('退出登录',async ()=>{
      close(false,true);
      await logout().catch(()=>{});
      endSession('',true);
    },{icon:'log-out'})
  ]);
}

function themeMenu() {
  const glyph = icon(themeIcons[root.dataset.theme]);
  const choices = [];
  const menu = headerMenu('theme-menu','切换主题',glyph,close=>{
    for(const [value,label] of Object.entries(themes)) {
      const choice = button(label,()=>{
        setTheme(value);
        close();
      },{icon:themeIcons[value]});
      choice.dataset.theme = value;
      choice.append(el('span',{class:'theme-tick','aria-hidden':'true'},'✓'));
      choices.push(choice);
    }
    return choices;
  });
  const trigger = menu.querySelector('summary');
  menu.syncTheme = ()=>{
    const mode = root.dataset.theme;
    glyph.className = 'icon glyph-'+themeIcons[mode];
    trigger.title = '切换主题 · '+themes[mode];
    trigger.setAttribute('aria-description','当前主题：'+themes[mode]);
    for(const choice of choices) choice.setAttribute('aria-pressed',String(choice.dataset.theme===mode));
  };
  menu.syncTheme();
  return menu;
}

function mobileCarrier() {
  if(!supports('cellular'))return el('span',{class:'mobile-carrier'},brandLogo(),'Sios');
  const bars=signalBars(0);
  const operator=el('span',{class:'mobile-operator'},'正在读取');
  const network=el('span',{class:'mobile-network'});
  const status=el('span',{class:'mobile-carrier'},brandLogo(),bars,operator,network);
  status.refresh=(data,expired)=>{
    const raw=data?.radio;
    const radio=servingRadio(raw,data?.uplink?.mode);
    const stale=expired || radio.stale;
    const cell=stale?null:radio.cell;
    const rsrp=cell?.rsrp;
    const level=Number.isFinite(rsrp) && rsrp<0 ? 1+[-105,-95,-85].filter(limit=>rsrp>=limit).length : 0;
    const name=stale?'读数过期':!raw||(!cell&&radio.pending)?'正在读取':
      cell?String(radio.operator||raw.operatorName||raw.plmn||'蜂窝网络').trim():'无服务';
    const tech=cell?networkLabel(raw,radio):'';
    if(operator.textContent!==name)operator.textContent=name;
    if(network.textContent!==tech)network.textContent=tech;
    [...bars.children].forEach((bar,i)=>bar.toggleAttribute('data-active',i<level));
    status.title=[name,tech,level?rsrp+' dBm':''].filter(Boolean).join(' · ');
  };
  return status;
}

function mountLayout() {
  configTasks=configuration({fail});
  const menus = [themeMenu(),panelMenu()];
  mobileHeading = el('span',{class:'mobile-title','aria-hidden':'true'});
  const header = el('header',{class:'app-header'},el('div',{class:'header-inner'},
    el('a',{class:'brand',href:'#overview','aria-label':'Sios · 网络面板'},el('span',{class:'brand-title'},'Sios · 网络面板'),mobileCarrier()),
    el('a',{class:'mobile-back back-link glass',hidden:true},icon('chevron-right'),el('span',{},'返回')),
    mobileHeading,navigation(false),el('div',{class:'header-tools'},routeVisible(powerPath())?headerBattery():null,supports('notifications_status') ? notifyUi.createTrigger() : null,menus)));
  activeView = el('div',{class:'page-pane'});
  pageHeading = el('h1');
  pageConnection = el('p',{class:'page-connection',hidden:true});
  readingsStatus = el('div',{class:'readings-status'},el('span',{role:'status','aria-live':'polite'}),
    button('立即重试',()=>{ void refreshReadings(true); }));
  readingsStatus.querySelector('button').hidden = true;
  navigationStatus = el('div',{class:'navigation-status',role:'status',hidden:true});
  connectionDetails = el('a',{class:'connection-details',href:'#overview/network',hidden:true},'网络拓扑');
  const main = el('main',{class:'main',id:'main',tabindex:'-1'},
    notifyUi.gatewayBanner,
    el('div',{class:'page-head'},el('nav',{class:'route-trail',hidden:true,'aria-label':'设置路径'}),pageHeading,
      connectionDetails,pageConnection),navigationStatus,readingsStatus,activeView);
  layout = el('div',{class:'layout',onclick:event=>{
    for(const menu of menus) if(!menu.contains(event.target)) menu.close(false,true);
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
    const anchor = event.target.closest?.('a[href^="#"]:not([target]):not([download])');
    if (!anchor?.hash) return;
    event.preventDefault();
    if (anchor.hash === location.hash) {
      if (anchor.matches('.tab-bar a, .brand')) window.scrollTo({top:0,behavior:'instant'});
      return;
    }
    if (anchor.matches('.mobile-back') && history.state?.siosFrom === anchor.hash) {
      history.back();
      return;
    }
    const oldURL = location.href;
    history.pushState({siosFrom: location.hash}, '', anchor.hash);
    window.dispatchEvent(new HashChangeEvent('hashchange', {oldURL, newURL:location.href}));
  }},
    header,main,navigation(true));
  app.replaceChildren(layout);
  if (!finishEntry) viewMotion(header.querySelector('.header-inner'), 'chrome');
  detachGlass = attachGlass(layout);
  if (supports('config_status')) void configTasks.recover();
}

function showHeading(route) {
  mobileHeading.textContent = pageHeading.textContent = route.title;
  layout.toggleAttribute('data-guide',route.base==='system/guide');
  const home = route.id === 'overview';
  pageHeading.parentElement.classList.toggle('overview-head',home);
  pageConnection.hidden = !home;connectionDetails.hidden=!home||!feature('topology');
  pageConnection.textContent = home ? uplinkSummary(snapshot) : '';
  layout.dataset.screen = navTab(route);
  layout.dataset.route = route.id;
  layout.toggleAttribute('data-detail',!!route.parent);
  const back=layout.querySelector('.mobile-back');
  back.hidden=!route.parent;
  if(route.parent){
    back.href='#'+route.parent;
    back.setAttribute('aria-label','返回'+routeInfo(route.parent).title);
    back.querySelector('span').textContent=routeInfo(route.parent).title;
  }
  const trail=layout.querySelector('.route-trail');
  const trailRoute=route.base==='internet/cellular/sms'&&route.thread!=null ? routeInfo(route.base) : route;
  if(trail.dataset.parent!==(trailRoute.parent||'')){
    trail.dataset.parent=trailRoute.parent||'';
    trail.hidden=!trailRoute.parent;
    const parents=parentScreens(trailRoute);
    trail.replaceChildren(...parents.map((parent,i)=>el('span',{class:'trail-step'},
      i?icon('chevron-right'):null,
      el('a',{href:'#'+parent.id,class:i===parents.length-1?'back-link':null,
        'aria-label':'返回'+parent.title},parent.title))));
  }
}

function releaseNavigationState(selected=pageKey||key()) {
  clearTimeout(navigationTimer);navigationTimer=0;
  clearTimeout(navigationWatchdog);navigationWatchdog=0;
  if(navigationStatus){
    navigationStatus.hidden=true;
    navigationStatus.classList.remove('sr-only');
  }
  if(layout)layout.removeAttribute('data-navigating');
  activeView?.removeAttribute('aria-busy');
  if(layout){setPendingTab(null);selectTab(selected);}
}

function setupFrame(content) {
  const frame=el('main',{id:'main',class:'onboarding-shell',tabindex:'-1'}, content);
  frame.dispose=()=>content.dispose?.();
  return frame;
}

function dismissSetup() {
  setupScreen?.dispose();
  setupScreen=null;
  configTasks?.dispose();configTasks=null;
  replaceRoute('overview');
  return render(true);
}

async function render(force = false) {
  if (!hasSession()) {
    if (!app.querySelector('.login-wrap')) loginScreen();
    return;
  }
  let startupData;
  if(!layout){
    if(setupScreen?.isConnected && !force){
      if(location.hash!==setupHash)replaceRoute(setupHash.slice(1));
      return;
    }
    const epoch=sessionEpoch;
    const wifiObserved=detailMethod(routeInfo(location.hash))==='wifi_radios';
    const request=setupStartup??=Promise.all([call('capabilities'),call('overview',wifiObserved?{wifi_observed:'1'}:{})]).then(async ([profile,data])=>{
      if(epoch!==sessionEpoch || !hasSession())return;
      setFeatures(profile);
      await preparePortable();
      if(epoch!==sessionEpoch || !hasSession())return;
      if(data && data.setup_step===undefined && supports('setup_status')){
        const status=await call('setup_status');
        return {...data,setup_step:status?.step??null};
      }
      return data;
    });
    try {
      startupData=await request;
      if(epoch!==sessionEpoch||!hasSession()||layout||setupStartup!==request)return;
      const step=startupData?.setup_step;
      if(!startupData || ((step!==undefined||supports('setup_status'))&&(!Number.isInteger(step)||step<0||step>4)))throw new Error('暂时无法核对首次设置进度。');
      const loginFrame = app.firstElementChild;
      if (loginFrame?.matches('.login-wrap')) {
        stopViewMotion(loginFrame.querySelector('.login-box'));
        stopViewMotion(loginFrame.querySelector('.login-toolbar'));
        if (!finishEntry) await leaveView(loginFrame);
        if (epoch!==sessionEpoch || !hasSession() || layout || setupStartup!==request) return;
      }
      if(step>0){
        if(!supports('setup_progress'))throw new Error('设备尚未完成首次设置，当前账号无法保存引导进度。');
        if(location.hash!==setupHash)replaceRoute(setupHash.slice(1));
        configTasks??=configuration({fail});
        setupScreen?.dispose();
        setupScreen=setupFrame(guidePage(startupData,{initialStep:step,call,apply,confirm,outlet,configure,logout,endSession,
          reload:()=>render(true),onFinish:dismissSetup}));
        app.replaceChildren(setupScreen);
        notifyUi.ingestOverview();
        if (!finishEntry) viewMotion(setupScreen.querySelector('.first-use-guide'), 'shell');
        document.title='首次设置 · Sios';
        window.scrollTo({top:0,behavior:'instant'});
        setupScreen.querySelector('#guide-step-title').focus({preventScroll:true});
        return;
      }
      if(location.hash===setupHash)replaceRoute('overview');
      if(setupScreen){setupScreen.dispose();setupScreen=null;configTasks?.dispose();configTasks=null;}
    } catch(error) {
      if(epoch!==sessionEpoch||!hasSession()||setupStartup!==request)return;
      setupScreen?.dispose();setupScreen=null;
      app.replaceChildren(setupFrame(el('section',{class:'onboarding-retry'},el('p',{role:'alert'},error.message),
        button('重新连接',()=>render(true),{primary:true}))));
      return;
    } finally {
      if(setupStartup===request)setupStartup=null;
    }
  }
  if (!location.hash) replaceRoute('overview');
  const target = key();
  if (target === 'system/usb' && /^#internet\/usb(?:[/?]|$)/.test(location.hash)) replaceRoute(target);
  const route = routeInfo(target);
  if(!routeVisible(route.base)){replaceRoute('overview');return render(true);}
  const focusOrigin=document.activeElement;
  const focusHeading=keyboardNavigation&&focusOrigin?.matches('a');
  if (!layout) mountLayout();
  if (target !== pageKey) {
    dismissConfirmation?.();
    for(const menu of layout.querySelectorAll('.header-menu')) menu.close(false,true);
  }
  const visible = activeView.firstElementChild;
  const switchedThread = !force && visible?.setThread && route.base === routeInfo(pageKey).base && (pageKey !== target || visible.currentThread !== route.thread) && visible.setThread(route) !== false;
  if (switchedThread) {
    pageKey = visible.viewKey = target;
    showHeading(route);
  }
  // The visible page stays mounted while data loads. Returning to it cancels
  // an unfinished navigation without rebuilding a form the user may be editing.
  if (force !== true && target === pageKey && activeView.childElementCount) {
    if (layout.hasAttribute('data-navigating')) {
      navigationRequest++;
      generation++;
      navigationRead?.abort();navigationRead=null;
      releaseNavigationState(pageKey);
    }
    return;
  }
  const request = ++navigationRequest;
  const token = ++generation;
  navigationRead?.abort();
  const read = new AbortController();
  navigationRead = read;
  const compactNavigation = !!pageKey && target !== pageKey && compactDock.matches;
  navigationStatus.hidden = true;
  navigationStatus.classList.toggle('sr-only', compactNavigation);
  layout.setAttribute('data-navigating','');
  activeView.setAttribute('aria-busy','true');
  setPendingTab(target);
  clearTimeout(navigationTimer);
  navigationTimer = setTimeout(()=>{
    if (request === navigationRequest && navigationStatus) {
      navigationStatus.textContent = '正在打开'+route.title+'…';navigationStatus.hidden = false;
    }
  },400);
  clearTimeout(navigationWatchdog);
  navigationWatchdog=setTimeout(()=>{
    if(request!==navigationRequest||!layout)return;
    navigationRequest++;generation++;
    if(navigationRead===read){navigationRead.abort();navigationRead=null;}
    const fallback=pageKey||'overview';
    if(target!==fallback)replaceRoute(fallback);
    if(!pageKey){
      pageKey=fallback;
      const fallbackRoute=routeInfo(fallback);
      showHeading(fallbackRoute);
      document.title=fallbackRoute.title+' · Sios · 网络面板';
      activeView.replaceChildren(pageMessage('设备响应超时','当前页面未能加载。可以重试或查看其他页面。',
        {tone:'error',action:button('重试',()=>{void render(true);},{icon:'refresh-cw'})}));
    }
    releaseNavigationState(fallback);
    if(navigationStatus){
      navigationStatus.textContent='\u8bbe\u5907\u54cd\u5e94\u8d85\u65f6\uff0c\u5df2\u53d6\u6d88\u672c\u6b21\u9875\u9762\u5207\u6362\uff1b\u53ef\u4ee5\u7ee7\u7eed\u64cd\u4f5c\u6216\u91cd\u65b0\u6253\u5f00\u8be5\u9875\u9762\u3002';
      navigationStatus.hidden=false;
    }
  },15_000);
  if (!pageKey) {
    showHeading(route);
    selectTab(target);
    activeView.replaceChildren(el('div',{class:'group initial-load'},hint('正在读取设备状态…')));
  }
  const method = detailMethod(route);
  const retained = force === true ? null : retainedViews.get(target);
  try {
    // Prepare the next view before swapping it in. The header and dock remain mounted.
    const [data,details] = await Promise.all([
      retained?.pending ? snapshot : startupData && method!=='wifi_radios' ? startupData : call('overview',method==='wifi_radios'?{wifi_observed:'1'}:{},read.signal),
      method && !retained ? readRouteDetails(route,method, route.base==='devices/client'?{device_names:'1'}:method === 'cellular' ? {modem:routeModem(route)} : {},read.signal).then(data=>({data})).catch(error=>{
        if (error.code === 'session') throw error;
        return {error:error.message};
      }) : null
    ]);
    if (request !== navigationRequest || token !== generation || target !== key() || !hasSession()) return;
    const changed = pageKey !== target;
    const previous = pageKey;
    if (changed && previous && !compactNavigation) {
      // Stop the request timer before animating the result.
      clearTimeout(navigationWatchdog);
      clearTimeout(navigationTimer);
      await leaveView(activeView, read.signal);
      if (request !== navigationRequest || token !== generation || target !== key() || !hasSession()) return;
    }
    if (!retained?.pending) updateReadings(data,route);
    const content = retained || portableView(route,details,snapshot,{call,apply,confirm,configure,render}) || views[route.tab](snapshot,details,route);
    if (content.routeTitle) route.title = content.routeTitle;
    if(!retained && ['internet','internet/cellular','system'].includes(route.base) && content.classList.contains('settings-directory')){
      directorySearch(content,route.title,directoryQueries.get(target)||'',value=>directoryQueries.set(target,value));
    }
    if (!retained) content.loadFailed = !!details?.error && route.tab !== 'overview' && route.base!=='devices/client';
    content.viewKey = target;
    if (!retained) bindPendingOperations(content);
    if (retained && !retained.pending) retainedViews.delete(target);
    if (changed && previous) scrollPositions.set(previous,window.scrollY);
    pageKey = target;
    showHeading(route);
    selectTab(target);
    const returning = changed && keyboardNavigation ? returnDestination(previous, target) : null;
    const focusUnchanged = document.activeElement === focusOrigin || document.activeElement === document.body;
    const moveFocus = keyboardNavigation && focusUnchanged && (focusHeading || returning);
    replaceActiveView(content);
    if (details?.error) showFreshness({code:'detail'});
    if (changed) {
      const motion = compactNavigation ? 'compact-page' : previous ? 'page' : 'shell';
      if (previous || !finishEntry) {
        viewMotion(activeView, motion, previous ? pageOffset(previous, target) : 0);
        if (!previous) viewMotion(pageHeading.parentElement, 'shell');
      }
      window.scrollTo({top:scrollPositions.get(target) || 0,behavior:'instant'});
      if (moveFocus) {
        const opener = returning && [...content.querySelectorAll('a[href^="#"]')].find(link =>
          link.hash.slice(1) === returning && link.getClientRects().length);
        if (!opener) pageHeading.tabIndex = -1;
        (opener || pageHeading).focus({preventScroll:true});
      }
    }
    document.title=route.title+' · Sios · 网络面板';
  } catch (err) {
    if (request !== navigationRequest) return;
    fail(err);
    if (err.code !== 'session') {
      showFreshness(err);
      if (!pageKey) activeView.replaceChildren(errorPage('暂时无法读取',err.message));
      else {
        if (target !== pageKey) replaceRoute(pageKey);
        notify(err.message);
      }
    }
  } finally {
    if (navigationRead===read) {read.abort();navigationRead=null;}
    if (request === navigationRequest && layout) {
      releaseNavigationState(pageKey || target);
    }
  }
}

document.querySelector('.skip').addEventListener('click',event=>{
  event.preventDefault();
  const main = document.getElementById('main');
  if (!main) return;
  main.setAttribute('tabindex','-1');
  main.focus();
});
if ('scrollRestoration' in history) history.scrollRestoration = 'manual';
let observedHash = location.hash;
function replaceRoute(key) {
  history.replaceState(history.state, '', '#'+key);
  observedHash = location.hash;
}
function onRouteChange() {
  if (location.hash === observedHash) return;
  observedHash = location.hash;
  void render();
}
addEventListener('popstate',onRouteChange);
addEventListener('hashchange',onRouteChange);
addEventListener('pagehide',()=>dismissConfirmation?.());
async function pollReadings(checkConnection = false) {
  showFreshness();
  if (!hasSession() || document.hidden || busy || polling || layout?.hasAttribute('data-navigating') || !pageKey) return;
  const epoch = sessionEpoch;
  polling = true;
  try {
    if (checkConnection && manualRead(routeInfo(pageKey))) {
      const route = pageKey;
      await call('overview');
      if (epoch === sessionEpoch && route === pageKey && readingError.startsWith('连接中断')) {
        readingError = '';
        showFreshness();
      }
    } else await refreshReadings();
  } catch (error) {
    if (epoch === sessionEpoch && error.code !== 'session') showFreshness(error);
  } finally {
    if (epoch === sessionEpoch) polling = false;
  }
}
setInterval(() => {
  if (pageKey === 'overview' || pageKey === 'devices') void pollReadings();
}, TRAFFIC_SAMPLE_MS);
setInterval(() => {
  if (pageKey !== 'overview' && pageKey !== 'devices') void pollReadings();
}, 5_500);
document.addEventListener('visibilitychange',()=>{ if (!document.hidden) void pollReadings(true); });
addEventListener('pageshow',event=>{ if (event.persisted) void pollReadings(true); });
addEventListener('online',()=>{ void pollReadings(true); });
addEventListener('offline',()=>{ if (hasSession()) showFreshness({code:'offline'}); });
addEventListener('beforeunload',event=>{
  if (!hasDrafts() && ![...smsDrafts.values()].some(drafts=>drafts.size)) return;
  event.preventDefault();
  event.returnValue = '';
});
void render();
