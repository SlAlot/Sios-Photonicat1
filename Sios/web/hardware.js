import {operationNotice} from './operation-notice.js';
import {el, button, card, field, hint, icon, select, settingsPage} from './ui.js';

const actions = {lights:'切换面板灯',wps:'启动 WPS 配对',disabled:'不执行操作'};
const lamps = Object.entries({power:'电源',status:'系统状态',wifi:'Wi-Fi',sim:'SIM 卡',mobile:'蜂窝网络',signal_1:'信号灯 1',signal_2:'信号灯 2',signal_3:'信号灯 3'});

function lampSwitch(label) {
  return el('button', {type:'button', class:'ios-switch', role:'switch', 'aria-label':label},
    el('span', {class:'switch-track', 'aria-hidden':'true'}, el('span')));
}

function lightsPage(data, call) {
  const defaults = {mode:'disabled', start:'22:00', end:'07:00', lamps:{}};
  const schedule = {...defaults, ...data.schedule};
  schedule.lamps = Object.fromEntries(lamps.map(([key]) => [key, schedule.lamps?.[key] === true]));
  let saved = {dark:data.dark, lamps:data.lamps, schedule};
  let dark = saved.dark;
  let lampsEnabled = {...saved.lamps};
  let saving = false;
  const settingsNotice = operationNotice();
  const save = button('保存定时设置', null, {primary:true, submit:true});
  const master = lampSwitch('面板灯光');
  const description = el('small');
  const masterRow = el('label', {class:'switch-row panel-light-master'},
    el('span', {class:'setting-symbol', 'data-glyph':'panel-light'}, icon('panel-light')),
    el('span', {class:'switch-copy'}, el('strong', {}, '面板灯光'), description), master);
  const controls = lamps.map(([name, label]) => {
    const toggle = lampSwitch(label);
    toggle.addEventListener('click', () => {
      lampsEnabled[name] = !lampsEnabled[name];
      applyLights(lampSettings());
    });
    return {name, toggle, row:el('label', {class:'switch-row'}, el('strong', {class:'switch-copy'}, label), toggle)};
  });
  const list = el('div', {class:'panel-light-list'}, controls.map(({row}) => row));
  const mode = select('schedule_mode', {disabled:'不启用', off:'关闭全部面板灯', selected:'仅保留所选指示灯'}, schedule.mode);
  const start = el('input', {type:'time', name:'schedule_start', value:schedule.start});
  const end = el('input', {type:'time', name:'schedule_end', value:schedule.end});
  const choices = lamps.map(([key, label]) => {
    const input = el('input', {type:'checkbox', name:key});
    input.checked = schedule.lamps[key];
    return {key, input, row:el('label', {}, input, el('span', {}, label))};
  });
  const times = el('div', {class:'panel-light-schedule-fields'}, field('开始时间', start), field('结束时间', end));
  const selection = el('fieldset', {class:'panel-light-schedule-lamps'}, el('legend', {}, '定时保留的指示灯'),
    el('div', {class:'panel-light-schedule-grid'}, choices.map(({row}) => row)));
  const scheduleCard = card('定时灯光', el('div', {class:'panel-light-schedule'},
    field('每日定时', mode), times, selection, hint('以路由器时间为准，支持跨午夜，到点恢复日常设置。'), save));
  const lampSettings = () => ({dark, lamps:{...lampsEnabled}});
  const scheduleSettings = () => ({
    mode:mode.value, start:start.value || defaults.start, end:end.value || defaults.end,
    lamps:Object.fromEntries(choices.map(({key,input}) => [key,input.checked]))
  });
  const sameLamps = (first, second) => lamps.every(([name]) => first[name] === second[name]);
  const form = el('form', {class:'stack settings-page panel-lights'},
    card(null, masterRow), scheduleCard, card('指示灯', list),
    hint('开启的指示灯随设备状态亮灭。网口灯独立工作。'));

  function paint() {
    master.setAttribute('aria-checked', String(!dark));
    master.setAttribute('aria-busy', String(saving));
    master.disabled = saving;
    description.textContent = dark ? '全部关闭，保留各灯设置' : '';
    list.classList.toggle('panel-light-list-muted', dark);
    for (const {name, toggle} of controls) {
      toggle.setAttribute('aria-checked', String(lampsEnabled[name]));
      toggle.setAttribute('aria-busy', String(saving && !dark));
      toggle.disabled = saving || dark;
    }
    const active = mode.value !== 'disabled';
    const selected = mode.value === 'selected';
    mode.disabled = saving;
    times.hidden = !active;
    selection.hidden = !selected;
    start.disabled = end.disabled = saving || !active;
    start.required = end.required = active;
    selection.disabled = saving || !selected;
    end.setCustomValidity(active && start.value && end.value === start.value ? '结束时间不能与开始时间相同。' : '');
    choices[0].input.setCustomValidity(selected && !choices.some(({input}) => input.checked)
      ? '请至少选择一个指示灯。' : '');
    const current = scheduleSettings();
    save.disabled = saving || (current.mode === saved.schedule.mode && current.start === saved.schedule.start
      && current.end === saved.schedule.end && sameLamps(current.lamps, saved.schedule.lamps));
  }
  async function applyLights(next) {
    saving = true;
    paint();
    settingsNotice.pending();
    try {
      const result = await call('hardware_save', {section:'lights', ...next});
      if (!result?.ok) throw new Error(result?.message || '保存失败。');
      saved = {...saved, ...next};
      settingsNotice.success();
    } catch (error) {
      dark = saved.dark;
      lampsEnabled = {...saved.lamps};
      settingsNotice.show('error','设置失败',{detail:error.message});
    } finally {
      saving = false;
      paint();
    }
  }
  master.addEventListener('click', () => {
    dark = !dark;
    applyLights(lampSettings());
  });
  scheduleCard.addEventListener('input', paint);
  form.addEventListener('submit', event => {
    event.preventDefault();
    if (save.disabled) return;
    const next = scheduleSettings();
    start.value = next.start;
    end.value = next.end;
    applyLights({...lampSettings(), schedule:next});
  });
  paint();
  return form;
}

export function usbControls(state,selectedProfile,uplink,output,lan=true) {
  const options={storage:'USB 主机（存储与外设）'};
  if(lan)options.ethernet='USB 转网口（LAN）';
  if(uplink)options.uplink='USB 上联';
  if(output)options.output='USB 对外供网';
  const mode=select('usb_mode',options,state);
  const profile = select('usb_profile',{
    ncm:'CDC-NCM · Windows 11 / Linux',
    ecm:'CDC-ECM · macOS / Linux',
    rndis:'RNDIS · 传统 Windows 兼容'
  },selectedProfile);
  const profileDetail = hint('');
  const profileField = el('div',{},field('对外供网协议',profile),profileDetail);
  const syncProfile=()=>{
    profileField.hidden=mode.value!=='output';
    profileDetail.textContent=usbProfileHint(profile);
  };
  mode.addEventListener('change',syncProfile);
  profile.addEventListener('change',syncProfile);
  syncProfile();
  return {mode,profile,profileField,known:Object.hasOwn(options,state)};
}

function usbProfileHint(profile) {
  return {
        ncm:'批量传输网络数据，适合 Windows 11 和支持 NCM 的 Linux 客户端。',
        ecm:'标准 USB 以太网，适合 macOS 和 Linux。',
        rndis:'远程 NDIS，适合依赖 RNDIS 驱动的 Windows 客户端。'
  }[profile.value] || '';
}

export function usbModeCard(...controls) {
  return card('USB 功能',el('form',{class:'form-section'},...controls));
}

export function diskKeepaliveCard(data, call, refresh, confirmSave) {
  if (!data?.available) return card('硬盘保活', hint('暂时无法读取硬盘状态，请刷新连接状态。'));
  const settingsNotice = operationNotice();
  const selected = new Set(data.selected);
  const runtime = new Map(data.runtime.map(item => [item.id, item]));
  const disks = data.devices.map(disk => {
    const capacity = disk.bytes / 2 ** 30;
    const name = `${disk.model.trim() || disk.name} · ${disk.name} · ${capacity.toLocaleString('zh-CN',{maximumFractionDigits:1})} GiB`;
    const run = runtime.get(disk.id);
    const detail = disk.reason || (data.enabled && selected.has(disk.id)
      ? run?.error || (run?.count ? `已完成 ${run.count} 次保活读取` : '等待保活读取') : '');
    const input = el('input', {type:'checkbox', value:disk.id, disabled:!disk.selectable});
    input.checked = disk.selectable && selected.has(disk.id);
    return {input, selectable:disk.selectable, row:el('label',{class:'setting-row check-label'},
      el('span',{class:'setting-copy'},el('span',{class:'setting-title'},name),detail ? el('small',{},detail) : null),input)};
  });
  const available = disks.some(disk => disk.selectable);
  const offline = data.selected.some(id => !data.devices.some(disk => disk.id === id && disk.selectable));
  const enabled = lampSwitch('启用硬盘保活');
  const awake = lampSwitch('防止 USB 自动挂起');
  const interval = el('input', {type:'number', name:'interval', min:10, max:3600, step:1, required:true, value:data.interval});
  const save = button('保存保活设置', null, {primary:true, submit:true});
  const toggleRow = (title, toggle) => el('div',{class:'setting-row'},el('span',{class:'setting-title'},title),toggle);
  let active = data.enabled;
  let keepAwake = data.usb_awake;
  let saving = false;
  const options = el('div',{class:'form-section'},
    ...disks.map(disk => disk.row),
    field('读取间隔（秒）', interval),
    toggleRow('防止 USB 自动挂起', awake),
    hint('每次直接读取 1 MiB。间隔应短于硬盘盒进入休眠的时间。'));
  const form = el('form',{class:'form-section'},
    toggleRow('启用硬盘保活', enabled),
    !available ? hint('请连接提供可识别标识的 USB 硬盘，再刷新连接状态。') : null,
    offline && data.enabled ? hint('有已选硬盘离线或不可用，重新接入后会继续保活。') : null,
    options,save);
  const targets = () => disks.filter(disk => disk.input.checked).map(disk => disk.input.value);
  const paint = () => {
    enabled.setAttribute('aria-checked', String(active));
    awake.setAttribute('aria-checked', String(keepAwake));
    enabled.setAttribute('aria-busy', String(saving && (available || active)));
    enabled.disabled = saving || (!available && !active);
    options.hidden = !active || !available;
    interval.disabled = !active || !available || saving;
    awake.setAttribute('aria-busy', String(saving && active && available));
    awake.disabled = interval.disabled;
    for (const disk of disks) disk.input.disabled = saving || !disk.selectable;
    save.disabled = saving || (active ? !targets().length || targets().length > 16 : !data.enabled);
  };
  enabled.addEventListener('click', () => { active = !active; paint(); });
  awake.addEventListener('click', () => { keepAwake = !keepAwake; paint(); });
  options.addEventListener('change',paint);
  form.addEventListener('submit', async event => {
    event.preventDefault();
    if (save.disabled) return;
    if (confirmSave && !await confirmSave()) return;
    saving = true;
    paint();
    settingsNotice.pending();
    try {
      const result = await call('hardware_save', {section:'disk_keepalive',disk_keepalive:{
        enabled:active, usb_awake:active ? keepAwake : data.usb_awake,
        interval:active ? Number(interval.value) : data.interval,
        devices:active ? targets() : data.selected
      }});
      if (!result?.ok) throw new Error(result?.message || '保存失败。');
      settingsNotice.success();
      await refresh().catch(error=>settingsNotice.show('warning','设置已保存',{detail:error.message}));
    } catch (error) {
      settingsNotice.show('error','设置失败',{detail:error.message});
    } finally {
      saving = false;
      paint();
    }
  });
  paint();
  return card('硬盘保活',form);
}

function usbEthernetLink(ethernet) {
  if (ethernet?.carrier == null) return '链路状态待确认';
  if (!ethernet.carrier) return '网线未连接';
  const speed = ethernet.speed_mbps;
  if (speed >= 1000) return speed / 1000 + ' Gbps';
  if (speed > 0) return speed + ' Mbps';
  return '网线已连接';
}

export function hardwarePage(section, details, call, host=null) {
  const titles = {buttons:'设备按键',lights:'设备灯光',usb:'USB 功能'};
  let data = details?.data;
  if (!data?.ok) return settingsPage(card(titles[section],hint(details?.error || '正在读取硬件状态…')));
  if(!host&&(!supports('hardware_save')||(section==='usb'&&feature('usb_mode_readonly')))){
    const state=section==='lights'?(data.dark?'灯光已关闭':'灯光已开启'):section==='usb'?[data.usb_mode,data.usb_profile].filter(Boolean).join(' · '):[actions[data.front],actions[data.wps]].filter(Boolean).join(' · ');
    return settingsPage(card(titles[section],hint(state||'暂无数据'),hint('当前账号或设备仅支持查看。')));
  }
  if (section === 'lights') return lightsPage(data, call);
  const settingsNotice = operationNotice();
  const note = el('p',{class:'form-status',role:'status','aria-live':'polite'});
  const save = button('保存',null,{primary:true,submit:true});
  const usbCard = section==='usb' ? usbModeCard() : null;
  const form = usbCard?.querySelector('form') || el('form',{class:'form-section'});
  let payload;
  let refreshUsb;
  let diskSection;
  if (section === 'buttons') {
    const front = select('front',actions,data.front);
    const wps = select('wps',actions,data.wps);
    const seconds = select('reset_seconds',{'5':'5 秒','6':'6 秒','7':'7 秒'},String(data.reset_seconds));
    form.append(field('前面板按键',front),field('背面 WPS 键',wps),
      hint('开放或增强开放网络可直接连接。测试 WPS 时，请使用已启用 WPS 的 2.4 GHz 或 5 GHz 密码网络。'),
      field('底部复位键',seconds),hint('按住时系统灯闪烁。达到设定时间会恢复出厂并重启。提前松开即可取消。'));
    payload = () => ({front:front.value,wps:wps.value,reset_seconds:Number(seconds.value)});
  } else {
    const {mode,profile,profileField}=usbControls(data.usb_mode,data.usb_profile,host?host.uplink:true,data.usb_output,!host);
    const policy = select('usb_policy',{backup:'网络备份',direct:'优先使用 USB',aggregate:'网络聚合'},data.usb_policy);
    const policyField = field('线路策略',policy);
    const uplink = select('usb_uplink_protocol',{
      auto:'自动识别',ncm:'CDC-NCM',ecm:'CDC-ECM',rndis:'RNDIS',
      eem:'CDC-EEM',...(!host?{ipheth:'iPhone 个人热点'}:{}),ethernet:'USB 转网口（WAN）'
    },data.usb_uplink_protocol || 'auto');
    const uplinkField = el('div',{},field('上联协议',uplink),
      hint('协议由接入的设备提供。手动选择后，Sios 只使用匹配的 USB 网卡。'));
    if(host&&!host.editable){
      mode.disabled=policy.disabled=uplink.disabled=true;
      save.hidden=save.disabled=true;
    }
    const adb = select('usb_adb',{'0':'关闭','1':'开启'},data.usb_adb || '0');
    const adbField = field('USB 调试（ADB）',adb);
    const serial = select('usb_serial',{'0':'关闭','1':'开启'},data.usb_serial || '0');
    const serialField = el('div',{},field('USB 调试串口（COM）',serial),
      hint('Windows 会分配两个 COM 端口。Sios 控制台用于系统登录，模组 AT 串口可直接发送 ATI。'));
    const status = el('p',{class:'hint',role:'status','aria-live':'polite'});
    const ethernetGuide = hint('接入 USB 转 RJ45 网卡后，网口加入局域网。要接入上游网线，请选「USB 上联」并选择「USB 转网口（WAN）」。');
    diskSection = el('div');
    const sync = () => {
      diskSection.hidden = data.usb_mode !== 'storage' || mode.value !== 'storage';
      policyField.hidden = mode.value !== 'uplink';
      uplinkField.hidden = mode.value !== 'uplink';
      ethernetGuide.hidden = mode.value !== 'ethernet';
      adbField.hidden = mode.value !== 'output';
      serialField.hidden = mode.value !== 'output' || !data.usb_serial_available;
      const ethernet = data.usb_ethernet;
      const link = ' · '+usbEthernetLink(ethernet);
      if(host&&data.usb_error){
        status.textContent=data.usb_error;
      } else if(host&&mode.value==='uplink'&&uplink.value!== 'auto'&&!data.usb_devices.some(d=>d.protocol===uplink.value)){
        status.textContent='等待匹配的 USB 网卡。';
      } else if (mode.value !== data.usb_mode) {
        status.textContent = mode.value === 'output' ? '请先卸载并拔出 USB 存储设备，再切换供网模式。' : '保存后切换工作模式。';
      } else if (mode.value === 'ethernet') {
        status.textContent = ethernet ? (ethernet.ready ? 'USB 网口已加入 LAN' : '已识别 USB 网卡，等待加入 LAN')+link
          : data.usb_host ? '等待 USB 转 RJ45 网卡接入。' : 'USB 主机暂不可用。';
      } else if (mode.value === 'uplink') {
        status.textContent = uplink.value !== (data.usb_uplink_protocol || 'auto') ? '保存后应用上联协议。'
          : ethernet ? (data.usb_online ? 'USB 网口已接入 WAN' : '已识别 USB 网卡，等待获取网络地址')+link
          : data.usb_online ? 'USB 上联已连接。'
          : data.usb_device ? '已识别 USB 网卡，等待获取网络地址。'
          : uplink.value === 'ethernet' ? '等待 USB 转 RJ45 网卡接入。'
          : host ? '等待匹配的 USB 网卡。接入手机时请开启 USB 网络共享。'
          : '等待匹配的 USB 网卡。接入手机时请开启 USB 网络共享，iPhone 需打开个人热点并确认信任。';
      } else if (mode.value === 'output') {
        const state = data.usb_gadget_state;
        status.textContent = state === 'configured' ? 'USB 网卡已连接。'
          : state === 'enumerated' ? '客户端已识别 USB 设备，正在等待网卡驱动连接。'
          : state === 'inactive' || state === 'unbridged' ? 'USB 供网接口未就绪。请重新保存设置。'
          : '等待客户端识别 USB 网卡。请用支持数据传输的线连接，必要时更换兼容协议。';
      } else {
        status.textContent = data.usb_host
          ? (data.usb_video ? 'USB 主机已就绪，可接入 U 盘、硬盘或 UVC 摄像头。' : 'USB 主机已就绪，可接入 U 盘、硬盘等外设。')
          : 'USB 主机暂不可用。';
      }
    };
    const refresh = button('刷新连接状态',async () => {
      refresh.disabled = true;
      try {
        await refreshUsb();
      } catch (error) {
        note.textContent = error.message || '读取连接状态失败。';
      } finally {
        refresh.disabled = false;
      }
    });
    const renderDisk = () => diskSection.replaceChildren(
      ...(host ? host.devices(data) : [diskKeepaliveCard(data.disk_keepalive, call, refreshUsb)]));
    refreshUsb = async () => {
      if(host){
        const fresh=await host.read();
        if(data.revision!==fresh.revision||data.usb_mode!==fresh.usb_mode||!!fresh.usb_error!==!!data.usb_error)return host.reload();
        data=fresh;
      } else data = await call('hardware_status');
      sync();
      renderDisk();
    };
    for (const control of [mode, profile, uplink, adb]) control.addEventListener('change',sync);
    form.append(field('工作模式',mode),policyField,uplinkField,...(host?[]:[profileField,adbField,serialField,ethernetGuide]),status,refresh);
    sync();
    renderDisk();
    payload = () => ({
      usb_mode:mode.value,usb_profile:profile.value,usb_policy:policy.value,
      usb_uplink_protocol:uplink.value,usb_adb:adb.value,usb_serial:serial.value
    });
  }
  form.append(save,note);
  form.addEventListener('submit',async event=>{
    event.preventDefault();
    if(save.disabled)return;
    save.disabled = true;
    try {
      if(host)return await host.save(data,payload(),note);
      settingsNotice.pending();
      const response = await call('hardware_save',{section,...payload()});
      if (!response?.ok) throw new Error(response?.message || '保存失败。');
      settingsNotice.success();
      if (refreshUsb) await refreshUsb().catch(() => {});
    } catch (error) {
      settingsNotice.show('error','设置失败',{detail:error.message});
    } finally {
      save.disabled = false;
    }
  });
  return settingsPage(usbCard || card(titles[section],form),diskSection);
}

import {supports,feature} from './features.js';
export function rebootSchedulePage(details, call) {
  let saved = details?.data;
  if (!saved) return settingsPage(card('定时重启', hint(details?.error || '正在读取重启计划…')));
  const notice = operationNotice();
  if(typeof saved.days!=='string'||!/^[1-7]{1,7}$/.test(saved.days)||typeof saved.enabled!=='boolean'||!/^([01][0-9]|2[0-3]):[0-5][0-9]$/.test(saved.time))
    return settingsPage(card('定时重启',hint('设备返回的重启计划不完整，暂时无法编辑。')));
  if(!supports('reboot_schedule_save'))return settingsPage(card('定时重启',hint(saved.enabled?'每周 '+saved.days+' · '+saved.time+'（只读）':'不自动重启（只读）')));
  const master = lampSwitch('定时重启');
  const summary = el('small');
  const row = el('label', {class:'switch-row panel-light-master'},
    el('span', {class:'setting-symbol','data-glyph':'reboot-clock'}, icon('reboot-clock')),
    el('span', {class:'switch-copy'}, el('strong', {}, '定时重启'), summary), master);
  const time = el('input', {type:'time',name:'time',value:saved.time});
  const repeat = select('repeat', {daily:'每天',custom:'自选星期'}, saved.days === '1234567' ? 'daily' : 'custom');
  const days = [...'一二三四五六日'].map((name, i) => {
    const key = String(i + 1);
    const input = el('input', {type:'checkbox', name:'day'+key});
    input.checked = saved.days.includes(key);
    return {key, input, label:el('label', {}, input, el('span', {}, '周'+name))};
  });
  const choices = el('fieldset', {class:'panel-light-schedule-lamps'}, el('legend', {}, '选择重启日期'),
    el('div', {class:'panel-light-schedule-grid'}, days.map(day => day.label)));
  const save = button('保存定时设置', null, {primary:true,submit:true});
  const fields = el('div', {class:'panel-light-schedule-fields'}, field('重复', repeat),field('重启时间', time));
  const form = el('form', {class:'stack settings-page panel-lights'},card(null,row),
    card('重启计划', el('div', {class:'panel-light-schedule'}, fields, choices,
      hint('按路由器本地时间执行。重启时网络会短暂中断。开机前 5 分钟、升级或安装软件期间跳过本次计划，不补执行。'),save)));
  let enabled = saved.enabled, busy = false;
  const selected = () => repeat.value === 'daily' ? '1234567' : days.filter(day => day.input.checked).map(day => day.key).join('');
  const values = () => enabled ? {enabled,time:time.value,days:selected()} : {enabled,time:saved.time,days:saved.days};
  function paint() {
    master.setAttribute('aria-checked', String(enabled));
    master.disabled = busy;
    fields.hidden = !enabled;
    choices.hidden = !enabled || repeat.value === 'daily';
    time.disabled = repeat.disabled = choices.disabled = busy || !enabled;
    const next = values();
    summary.textContent = !enabled ? '不自动重启' : !next.days ? '请至少选择一天' : !next.time ? '请选择时间' :
      (next.days === '1234567' ? '每天' : '每周'+[...next.days].map(d => '一二三四五六日'[d-1]).join('、'))+' '+next.time;
    save.disabled = busy || !next.days || !next.time ||
      (next.enabled === saved.enabled && next.time === saved.time && next.days === saved.days);
  }
  master.addEventListener('click', () => { enabled = !enabled; paint(); });
  form.addEventListener('change', paint);
  form.addEventListener('input', paint);
  form.addEventListener('submit', async event => {
    event.preventDefault();
    if (save.disabled) return;
    const next = values();
    busy = true;
    paint();
    notice.pending();
    try {
      saved = await call('reboot_schedule_save', next);
      notice.success();
    } catch (error) {
      notice.show('error','保存失败',{detail:error.message});
    } finally {
      busy = false;
      paint();
    }
  });
  paint();
  return form;
}
