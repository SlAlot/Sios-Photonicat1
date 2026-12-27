import {mountFeedbackLayer,operationNotice} from './operation-notice.js';
import {el, icon, button, card, hint, select, settingsPage} from './ui.js';
import {enhanceControls} from './controls.js';
import {surfaceMotion, reducedMotion} from './motion.js';

const gsap = globalThis.gsap;
const POLL_MS = 2600;
const compactMedia = matchMedia('(max-width: 767px)');

const CATEGORY_META = {
  sms: {label: '短信提醒', glyph: 'sms', actionLabel: '查看短信'},
  call: {label: '通话提醒', glyph: 'phone-call', actionLabel: '查看模组'},
  wired: {label: '网口状态', glyph: 'ethernet-port', actionLabel: '查看网口'},
  usb: {label: 'USB 状态', glyph: 'usb-connector', actionLabel: 'USB 功能'},
  network: {label: '网络状态', glyph: 'cellular', actionLabel: '查看网络'},
  quota: {label: '流量额度', glyph: 'data-quota', actionLabel: '查看流量限额'},
  system: {label: '系统状态', glyph: 'settings', actionLabel: '查看系统日志'},
  button: {label: '机身按键', glyph: 'panel-light', actionLabel: '查看设置'},
  update: {label: '系统更新', glyph: 'refresh-cw', actionLabel: '查看系统更新'}
};

const EVENT_META = {
  lock_boot: {glyph:'signal', actionLabel:'查看锁定设置'},
  qos_boot: {glyph:'traffic-priority', actionLabel:'切换调度模式'},
  qos_live_backup: {glyph:'wan-failover', actionLabel:'设置网络备份'},
  system_storage_low: {glyph: 'hard-drive', actionLabel: '查看软件商店'},
  device_temperature_high: {glyph: 'thermometer', actionLabel: '查看设备温度'},
  modem_temperature_high: {glyph: 'thermometer', actionLabel: '查看模组温度'}
};

const DEFAULT_SETTINGS = {
  enabled: true,
  popupEnabled: true,
  autoCloseSeconds: 3,
  categories: {wired: true, sms: true, call: true, usb: true, network: true, quota: true, system: true, update: true, button: true}
};

function toggleSwitch(label) {
  return el('button', {type: 'button', class: 'ios-switch', role: 'switch', 'aria-label': label},
    el('span', {class: 'switch-track', 'aria-hidden': 'true'}, el('span')));
}

function formatRelativeTime(timestampMs) {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return '刚刚';
  const now = Date.now();
  const diffSec = Math.max(0, Math.floor((now - timestampMs) / 1000));
  if (diffSec < 25) return '刚刚';
  if (diffSec < 60) return '不到 1 分钟前';
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)} 分钟前`;
  const date = new Date(timestampMs);
  const current = new Date(now);
  const hhmm = date.toLocaleTimeString('zh-CN', {hour: '2-digit', minute: '2-digit', hour12: false});
  if (date.toDateString() === current.toDateString()) return `今天 ${hhmm}`;
  const yesterday = new Date(now - 86400_000);
  if (date.toDateString() === yesterday.toDateString()) return `昨天 ${hhmm}`;
  return `${date.getMonth() + 1}月${date.getDate()}日 ${hhmm}`;
}

export async function copyTextSafe(text) {
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {}
  const previousFocus = document.activeElement;
  const area = el('textarea', {class: 'copy-buffer', readonly: 'readonly'}, text);
  const host = previousFocus?.closest('dialog[open]') || document.body;
  try {
    host.append(area);
    area.focus({preventScroll: true});
    area.select();
    area.setSelectionRange(0, text.length);
    return Boolean(document.execCommand('copy'));
  } catch {
    return false;
  } finally {
    area.remove();
    previousFocus?.focus({preventScroll: true});
  }
}

export function createNotificationSystem({call, hasSession, navigate, notify, confirm}) {
  let settings = {...DEFAULT_SETTINGS, categories: {...DEFAULT_SETTINGS.categories}};
  let items = [];
  let unreadCount = 0;
  let baselineId = 0;
  let lastRevision = 0;
  let initialized = false;
  let poll = null;
  let sessionGeneration = 0;
  let pendingRequest = Promise.resolve();
  let activeCenter = null;
  let activeSettingsSync = null;

  const gatewayTitle = el('strong');
  const gatewayDetail = el('span');
  const gatewayBanner = el('div', {class:'gateway-alert', role:'status', hidden:true},
    el('a', {href:'#internet/lan'}, icon('lan-dhcp'),
      el('span', {class:'gateway-copy'}, gatewayTitle, gatewayDetail),
      el('span', {class:'gateway-action'}, '修改 LAN 地址', icon('chevron-right'))));

  let duplicate = false;
  let lastGateway;
  window.addEventListener('sios-lan-conflict', event => {
    duplicate = event.detail;
    syncGateway(lastGateway ?? null);
  });
  function syncGateway(issue) {
    if (issue !== undefined) lastGateway = issue;
    if (duplicate) {
      gatewayTitle.textContent = '网关地址冲突';
      gatewayDetail.textContent = '局域网内有另一台设备使用本机地址。请先断开两台路由器之间的网线，再单独修改其中一台的 LAN 地址。';
      gatewayBanner.hidden = false;
      return;
    }
    if (issue === undefined) return;
    if (issue === null) {
      gatewayBanner.hidden = true;
      return;
    }
    const {kind, lan, prefix} = issue;
    const detail = {
      gateway: '上游网关和本机 LAN 地址都是 ' + lan + '。',
      server: '上游 DHCP 服务器与本机 LAN 地址相同（' + lan + '）。',
      address: '本机 WAN 和 LAN 同时使用 ' + lan + '。',
      subnet: '上游网络与本机 LAN（' + lan + '/' + prefix + '）网段重叠。'
    }[kind];
    if (!detail) return;
    const message = detail + '请将 LAN 改到不同网段。';
    if (gatewayDetail.textContent !== message) {
      gatewayTitle.textContent = kind === 'subnet' ? 'WAN 与 LAN 网段冲突' : '网关地址冲突';
      gatewayDetail.textContent = message;
    }
    gatewayBanner.hidden = false;
  }

  const triggers = new Set();
  const popupStack = el('div', {class: 'notify-popup-stack', 'aria-live': 'polite'});
  const livePopups = new Map();

  function ensurePopupHost() {
    if (!popupStack.isConnected) mountFeedbackLayer(popupStack);
  }

  function itemInfo({category, kind}) {
    const meta = CATEGORY_META[category] || {label: '系统通知', glyph: 'bell', actionLabel: '查看详情'};
    const health = (category === 'system' || category === 'network') && EVENT_META[kind];
    return health ? {...meta, ...health} : meta;
  }

  function syncTriggers(chime = false) {
    const countText = unreadCount > 99 ? '99+' : unreadCount > 0 ? String(unreadCount) : '';
    const label = unreadCount > 0 ? `通知中心（${unreadCount} 条未读）` : '通知中心';
    const expanded = String(Boolean(activeCenter && !activeCenter.closing));
    for (const entry of [...triggers]) {
      if (!entry.wrap.isConnected && entry.mountedOnce) {
        triggers.delete(entry);
        continue;
      }
      if (entry.wrap.isConnected) entry.mountedOnce = true;
      entry.btn.setAttribute('aria-label', label);
      entry.btn.title = label;
      entry.btn.setAttribute('aria-expanded', expanded);
      entry.badge.hidden = !countText;
      entry.badge.textContent = countText;
      if (chime) {
        entry.btn.removeAttribute('data-chime');
        void entry.btn.offsetWidth;
        entry.btn.setAttribute('data-chime', '');
      }
    }
  }

  function createTrigger() {
    const badge = el('span', {class: 'notify-badge', hidden: true});
    const btn = el('button', {
      type: 'button',
      class: 'notify-trigger header-tool',
      'aria-label': '通知中心',
      'aria-haspopup': 'dialog',
      'aria-expanded': 'false',
      onclick: () => {
        if (activeCenter && !activeCenter.closing) activeCenter.close(true);
        else openCenter(btn);
      }
    }, icon('bell'), badge);
    const wrap = el('div', {class: 'notify-header-wrap'}, btn);
    const entry = {wrap, btn, badge, mountedOnce: false};
    triggers.add(entry);
    syncTriggers(false);
    return wrap;
  }

  function mergeSettings(raw) {
    if (!raw || typeof raw !== 'object') return;
    settings = {
      enabled: raw.enabled !== false,
      popupEnabled: raw.popupEnabled !== false,
      autoCloseSeconds: [0, 3, 5, 8].includes(Number(raw.autoCloseSeconds)) ? Number(raw.autoCloseSeconds) : 3,
      categories: {
        wired: raw.categories?.wired !== false,
        sms: raw.categories?.sms !== false,
        call: raw.categories?.call !== false,
        usb: raw.categories?.usb !== false,
        network: raw.categories?.network !== false,
        quota: raw.categories?.quota !== false,
        system: raw.categories?.system !== false,
        update: raw.categories?.update !== false,
        button: raw.categories?.button !== false
      }
    };
  }

  function dismissPopup(id, immediate = false) {
    const record = livePopups.get(id);
    if (!record || (record.closing && !immediate)) return;
    record.closing = true;
    record.node.inert = true;
    clearTimeout(record.fallbackTimer);
    const remove = () => {
      if (livePopups.get(id) === record) livePopups.delete(id);
      record.node.remove();
    };
    if (immediate || reducedMotion.matches || !gsap || document.hidden) {
      remove();
      return;
    }
    gsap.to(record.node, {
      opacity: 0,
      y: -10,
      scale: 0.97,
      duration: 0.18,
      ease: 'power2.in',
      overwrite: 'auto',
      onComplete: remove
    });
  }

  function copyButton(value, label, onCopied) {
    const glyph = icon('copy');
    const action = el('span', {role: 'status'}, label);
    let reset;
    const btn = el('button', {
      type: 'button',
      class: 'notify-code-btn',
      'aria-label': `${label} ${value}`,
      onclick: async () => {
        if (!await copyTextSafe(value)) {
          action.textContent = '复制失败';
        } else {
          btn.dataset.copied = 'true';
          glyph.className = 'icon glyph-check';
          action.textContent = '已复制';
          onCopied?.();
        }
        clearTimeout(reset);
        reset = setTimeout(() => {
          delete btn.dataset.copied;
          glyph.className = 'icon glyph-copy';
          action.textContent = label;
        }, 2500);
      }
    }, el('span', {class: 'notify-code-value', dir: 'ltr'}, value),
    el('span', {class: 'notify-copy-action'}, glyph, action));
    return btn;
  }

  function eventTime(item, className) {
    const date = new Date(item.timestampMs);
    if (!item.timestampMs || Number.isNaN(date.getTime())) return null;
    const exact = date.toLocaleString('zh-CN', {hour12: false});
    return el('time', {class: className, datetime: date.toISOString(), title: exact}, formatRelativeTime(item.timestampMs));
  }

  function jumpArrow(label, onClick) {
    return el('button', {
      type: 'button',
      class: 'notify-jump-btn',
      title: label,
      'aria-label': label,
      onclick: onClick
    }, icon('chevron-right'));
  }

  function updateExistingPopup(item) {
    const existing = livePopups.get(item.id);
    if (!existing || existing.closing) return false;
    if (existing.wps && item.kind !== 'wps_active') {
      dismissPopup(item.id);
      return true;
    }
    existing.titleNode.textContent = item.title;
    existing.textNode.textContent = item.body;
    existing.tile.dataset.ringing = String(item.kind === 'call_incoming');
    if (item.phone && item.phone !== '未知号码' && !existing.actions.querySelector('.notify-code-btn') && item.category === 'call') {
      existing.actions.prepend(copyButton(item.phone, '复制号码'));
    }
    return true;
  }

  function showPopup(item, remainingMs = 0) {
    if (!hasSession()) return;
    if (updateExistingPopup(item)) return;
    if (!settings.enabled || !settings.popupEnabled) return;

    if (item.kind === 'lock_boot' && !settings.categories.network) return;
    if (item.kind === 'qos_boot' || item.kind === 'lock_boot') {
      const key=item.kind === 'lock_boot' ? 'sios.lock.boot' : 'sios.qos.boot', token=item.id+'-'+item.timestampMs;
      try {
        if (localStorage.getItem(key)===token) return;
        localStorage.setItem(key,token);
      } catch {}
    }
    if (item.kind === 'sms_incoming') {
      if (!settings.categories.sms) return;
      try { sessionStorage.setItem('sios.sms.popup', item.id+'-'+item.timestampMs); } catch {}
    }
    const wps = item.kind === 'wps_active';
    if (wps && remainingMs <= 0) return;
    ensurePopupHost();
    // Keep at most 2 concurrent floating popups on screen so rapid events stay clean
    const openIds = [...livePopups].filter(([, record]) => !record.closing).map(([id]) => id);
    while (openIds.length >= 2) {
      const index = openIds.findIndex(id => !livePopups.get(id).wps);
      dismissPopup(openIds.splice(index < 0 ? 0 : index, 1)[0], true);
    }

    const meta = itemInfo(item);
    const tile = el('span', {
      class: 'notify-cat-tile',
      'data-cat': item.category,
      'data-ringing': String(item.kind === 'call_incoming')
    }, icon(meta.glyph));

    const titleNode = el('strong', {class: 'notify-popup-title'}, item.title);
    const textNode = el('p', {class: item.kind === 'lock_boot' ? 'notify-popup-text notify-lock-warning' : 'notify-popup-text'}, item.body);
    const jumpToItem = () => {
      void markRead(item.id);
      dismissPopup(item.id, false);
      if (item.href) navigate(item.href.replace(/^#/, ''));
      else openCenter();
    };

    const bodyArea = el('div', {class: 'notify-popup-body'},
      titleNode,
      el('div', {class: 'notify-popup-meta'},
        el('span', {class: 'notify-popup-tag'}, meta.label),
        eventTime(item, 'notify-popup-time')),
      textNode
    );

    const closeBtn = el('button', {
      type: 'button',
      class: 'notify-popup-close',
      'aria-label': '关闭提醒小窗',
      title: '关闭',
      onclick: event => {
        event.stopPropagation();
        dismissPopup(item.id, false);
      }
    }, el('span', {class: 'notify-close-glyph', 'aria-hidden': 'true'}));

    const actions = el('div', {class: 'notify-popup-actions'});
    if (item.code) {
      actions.append(copyButton(item.code, '复制验证码', () => { void markRead(item.id); }));
    } else if (item.category === 'call' && item.phone && item.phone !== '未知号码') {
      actions.append(copyButton(item.phone, '复制号码'));
    }
    actions.append(jumpArrow(item.href ? meta.actionLabel : '查看通知', jumpToItem));

    const autoSeconds = Number.isFinite(settings.autoCloseSeconds) ? settings.autoCloseSeconds : 3;

    const popup = el('section', {
      class: 'notify-popup header-surface',
      'data-cat': item.category,
      role: 'group',
      'aria-label': meta.label
    },
      el('div', {class: 'notify-popup-main'}, tile, bodyArea, closeBtn),
      actions
    );

    const record = {node: popup, titleNode, textNode, tile, actions, wps, closing: false, fallbackTimer: 0};
    livePopups.set(item.id, record);
    popupStack.prepend(popup);

    if (wps) {
      record.fallbackTimer = setTimeout(() => dismissPopup(item.id), remainingMs);
    } else if (autoSeconds > 0) {
      const hovered = new Set();
      let remaining = autoSeconds * 1000;
      let started = 0;
      const resume = reason => {
        hovered.delete(reason);
        if (hovered.size || record.closing || record.fallbackTimer) return;
        started = performance.now();
        record.fallbackTimer = setTimeout(() => dismissPopup(item.id), remaining);
      };
      const pause = reason => {
        hovered.add(reason);
        if (!record.fallbackTimer) return;
        clearTimeout(record.fallbackTimer);
        record.fallbackTimer = 0;
        remaining = Math.max(0, remaining - (performance.now() - started));
      };
      popup.addEventListener('pointerenter', event => { if (event.pointerType !== 'touch') pause('pointer'); });
      popup.addEventListener('pointerleave', () => resume('pointer'));
      popup.addEventListener('focusin', () => pause('focus'));
      popup.addEventListener('focusout', event => { if (!popup.contains(event.relatedTarget)) resume('focus'); });
      resume();
    }
  }

  function applySnapshot(data) {
    if (!data || typeof data !== 'object') return;
    syncGateway(data.gatewayConflict);
    mergeSettings(data.settings);
    if (data.smsRevision != null)
      window.dispatchEvent(new CustomEvent('sios-inbox', {detail: data.smsRevision}));
    const nextId = Number(data.latestId) || 0;
    const nextRevision = Number(data.revision) || 0;
    const snapshot = Array.isArray(data.items) ? data.items : null;
    const restarted = nextId < baselineId || nextRevision < lastRevision;
    const count = Number(data.unreadCount);
    if (Number.isFinite(count)) unreadCount = count;
    if (snapshot) {
      let chimed = false;
      const serverNow = Number(data.nowMs) || Date.now();
      const remaining = row => Number(row.expiresAtMs) - serverNow;
      if (initialized && !restarted) {
        const previous = new Map(items.map(row => [row.id, row]));
        for (const row of [...snapshot].reverse()) {
          const becameMissed = row.kind === 'call_missed' && previous.get(row.id)?.kind === 'call_incoming';
          if (!row.read && (row.id > baselineId || (becameMissed && settings.categories.call))) {
            showPopup(row, remaining(row));
            chimed = true;
          } else {
            updateExistingPopup(row);
          }
        }
      }
      if (!initialized || restarted) {
        for (const id of livePopups.keys()) dismissPopup(id,true);
        const boot=snapshot.find(row=>row.kind==='qos_boot' && row.id===data.qosBootId && !row.read);
        if (boot) showPopup(boot,0);
        const recent = snapshot.find(row => row.kind === 'sms_incoming' && !row.read &&
          serverNow >= row.timestampMs && serverNow - row.timestampMs < 30000);
        if (recent) {
          let seen = false;
          try { seen = sessionStorage.getItem('sios.sms.popup') === recent.id+'-'+recent.timestampMs; } catch {}
          if (!seen) showPopup(recent);
        }
        const activeWps = snapshot.find(row => !row.read && row.kind === 'wps_active' && remaining(row) > 0);
        if (activeWps) showPopup(activeWps, remaining(activeWps));
        const lock = snapshot.find(row => row.kind === 'lock_boot' && row.id === data.lockBootId && !row.read);
        if (lock) showPopup(lock);
      }
      const ids = new Set(snapshot.map(row => row.id));
      for (const id of livePopups.keys()) {
        if (!ids.has(id)) dismissPopup(id, true);
      }
      items = snapshot;
      initialized = true;
      baselineId = nextId;
      lastRevision = nextRevision;
      syncTriggers(chimed);
    }
    if (!settings.enabled || !settings.popupEnabled) {
      for (const id of livePopups.keys()) dismissPopup(id, true);
    }
    activeCenter?.renderList();
    activeSettingsSync?.();
  }

  // Serialize requests from this page. Drop replies that belong to an earlier session.
  function request(method, args) {
    const generation = sessionGeneration;
    const result = pendingRequest.then(async () => {
      if (generation !== sessionGeneration || !hasSession()) return null;
      const data = await call(method, typeof args === 'function' ? args() : args);
      if (generation !== sessionGeneration || !hasSession()) return null;
      applySnapshot(data);
      return data;
    });
    pendingRequest = result.catch(() => {});
    return result;
  }

  function refreshStatus(full = false) {
    if (!hasSession()) return;
    if (poll) return poll;
    const flight = request('notifications_status', () => !initialized || full
      ? {}
      : {latest_id: String(baselineId), revision: String(lastRevision)})
      .catch(() => null).finally(() => { if (poll === flight) poll = null; });
    poll = flight;
    return flight;
  }

  async function notificationAction(action, args = {}) {
    try {
      return await request('notifications_action', {action, ...args});
    } catch (error) {
      notify?.(error?.message || '通知操作失败，请重试。');
      return null;
    }
  }

  function markRead(id = 'all') {
    return notificationAction('mark_read', {id: String(id)});
  }

  function dismissItem(id) {
    return notificationAction('dismiss', {id: String(id)});
  }

  function clearAll() {
    return notificationAction('clear');
  }

  function openCenter(opener = document.activeElement) {
    if (!hasSession()) return;
    if (activeCenter) {
      if (activeCenter.closing) activeCenter.finish(false);
      else return;
    }
    const existingDialog = document.querySelector('dialog[open]');
    if (existingDialog) return;

    let filter = 'all';
    const countLabel = el('span', {class: 'notify-center-count', role: 'status'});
    const markAllBtn = el('button', {
      type: 'button',
      class: 'notify-icon-btn',
      title: '全部已读',
      'aria-label': '全部已读',
      onclick: () => { void markRead('all'); }
    }, icon('check'));
    const clearBtn = el('button', {
      type: 'button',
      class: 'notify-icon-btn',
      title: '清空',
      'aria-label': '清空',
      onclick: async () => {
        if (!items.length) return;
        if (confirm && !await confirm('清空历史通知', '清空通知中心中的所有记录？短信收件箱里的内容会保留。', '清空记录', true)) return;
        await clearAll();
      }
    }, icon('trash'));
    const settingsBtn = el('button', {
      type: 'button',
      class: 'notify-icon-btn',
      'aria-label': '通知提醒设置',
      title: '通知提醒设置',
      onclick: () => {
        close(false, () => navigate('system/notifications'));
      }
    }, icon('settings'));
    const closeBtn = el('button', {
      type: 'button',
      class: 'notify-icon-btn',
      'aria-label': '关闭通知中心',
      title: '关闭',
      onclick: () => close(true)
    }, icon('circle-x'));

    const filtersDef = [
      ['all', '全部'],
      ['unread', '未读'],
      ['read', '已读']
    ];
    const filterButtons = filtersDef.map(([key, label]) => {
      const chip = el('button', {
        type: 'button',
        class: 'notify-filter-chip',
        'aria-pressed': String(key === filter),
        onclick: () => {
          filter = key;
          for (const b of filterButtons) b.chip.setAttribute('aria-pressed', String(b.key === filter));
          renderList();
        }
      }, label);
      return {key, chip};
    });

    const listNode = el('div', {class: 'notify-list'});
    const itemNodes = new Map();
    const leaving = new Set();
    let shownKey = null;
    let shownFilter = null;
    let groupExit = null;

    const dialog = el('dialog', {
      class: 'notify-center header-surface',
      'aria-labelledby': 'notify-center-title'
    },
      el('header', {class: 'notify-center-head'},
        el('div', {class: 'notify-center-title-wrap'},
          el('h2', {id: 'notify-center-title'}, '通知中心'),
          countLabel),
        el('div', {class: 'notify-center-tools'}, settingsBtn, closeBtn)),
      el('div', {class: 'notify-center-controls'},
        el('div', {class: 'notify-filters', role: 'group', 'aria-label': '按阅读状态筛选'},
          filterButtons.map(entry => entry.chip)),
        el('div', {class: 'notify-center-tools', role: 'group', 'aria-label': '管理通知'}, markAllBtn, clearBtn)),
      listNode
    );

    const motion = surfaceMotion(dialog, () => compactMedia.matches ? 'menu' : 'popover');
    const session = {closing: false, close, finish, renderList};
    activeCenter = session;
    syncTriggers(false);

    function finish(restoreFocus, afterClose) {
      if (activeCenter !== session) return;
      activeCenter = null;
      motion.cancel();
      groupExit?.kill();
      for (const row of listNode.children) gsap?.killTweensOf(row);
      leaving.clear();
      if (dialog.open) dialog.close();
      dialog.remove();
      syncTriggers(false);
      if (restoreFocus && opener?.isConnected && opener.getClientRects?.().length) {
        opener.focus({preventScroll: true});
      }
      afterClose?.();
    }

    function close(restoreFocus = false, afterClose = null) {
      if (session.closing) return;
      session.closing = true;
      dialog.inert = true;
      syncTriggers(false);
      motion(false, () => finish(restoreFocus, afterClose));
    }

    function filteredItems() {
      if (filter === 'all') return items;
      return items.filter(item => filter === 'read' ? item.read : !item.read);
    }

    function removeRow(row, nextRow) {
      if (row.contains(document.activeElement)) {
        (nextRow?.querySelector('.notify-row-tool:not([hidden]):not(:disabled)') || closeBtn)
          .focus({preventScroll: true});
      }
      row.inert = true;
      row.dataset.leaving = '';
      leaving.add(row);
      const height = row.offsetHeight;
      gsap.fromTo(row, {height}, {
        height: 0, paddingTop: 0, paddingBottom: 0, x: 8, autoAlpha: 0,
        duration: 0.23, ease: 'power2.inOut', overwrite: true,
        onComplete: () => {
          leaving.delete(row);
          row.remove();
          if (itemNodes.get(Number(row.dataset.id))?.node === row) itemNodes.delete(Number(row.dataset.id));
          if (activeCenter === session && !session.closing && !listNode.childElementCount) {
            shownKey = null;
            renderList();
          }
        }
      });
    }

    function renderList() {
      if (session.closing) return;
      const countText = unreadCount > 0 ? `${unreadCount} 条未读` : items.length ? `共 ${items.length} 条` : '暂无未读';
      if (countLabel.textContent !== countText) countLabel.textContent = countText;
      countLabel.dataset.unread = String(unreadCount > 0);
      markAllBtn.disabled = unreadCount === 0;
      clearBtn.disabled = items.length === 0;
      if (groupExit) return;

      const visible = filteredItems();
      const alive = new Set(items.map(item => item.id));
      for (const id of itemNodes.keys()) {
        if (!alive.has(id)) itemNodes.delete(id);
      }
      const viewKey = JSON.stringify([filter, visible]);
      if (viewKey === shownKey) return;
      const sameFilter = shownFilter === filter;
      const animate = sameFilter && dialog.open && !document.hidden && !reducedMotion.matches && gsap;
      shownKey = viewKey;
      shownFilter = filter;
      if (!animate) {
        for (const row of leaving) {
          gsap?.killTweensOf(row);
          row.remove();
          if (itemNodes.get(Number(row.dataset.id))?.node === row) itemNodes.delete(Number(row.dataset.id));
        }
        leaving.clear();
      }
      const previous = [...listNode.children].filter(row => !leaving.has(row));
      const shownIds = new Set(visible.map(item => item.id));
      const removed = previous.filter(row => row.dataset.id && !shownIds.has(Number(row.dataset.id)));
      if (animate && removed.length > 1 && !visible.length) {
        if (listNode.contains(document.activeElement)) closeBtn.focus({preventScroll: true});
        listNode.inert = true;
        groupExit = gsap.to(listNode, {
          autoAlpha: 0, y: -5, duration: 0.17, ease: 'power2.in',
          onComplete: () => {
            for (const row of listNode.children) gsap.killTweensOf(row);
            for (const row of removed) {
              if (itemNodes.get(Number(row.dataset.id))?.node === row) itemNodes.delete(Number(row.dataset.id));
            }
            leaving.clear();
            listNode.replaceChildren();
            gsap.set(listNode, {clearProps: 'opacity,visibility,transform'});
            listNode.inert = false;
            groupExit = null;
            shownKey = null;
            renderList();
          }
        });
        return;
      }
      if (animate && removed.length === 1) {
        const row = removed[0];
        const survivors = previous.filter(child => shownIds.has(Number(child.dataset.id)));
        const next = survivors.find(child => row.compareDocumentPosition(child) & Node.DOCUMENT_POSITION_FOLLOWING);
        removeRow(row, next || survivors.at(-1));
      }
      if (!visible.length) {
        if (leaving.size) {
          for (const row of previous) if (!leaving.has(row)) row.remove();
          return;
        }
        const emptyTitle = {all: '暂无历史通知', unread: '没有未读通知', read: '没有已读通知'}[filter];
        listNode.replaceChildren(
          el('div', {class: 'notify-empty'},
            el('span', {class: 'notify-empty-icon'}, icon('bell')),
            el('strong', {}, emptyTitle))
        );
        return;
      }

      const entering = [];
      const cards = visible.map(item => {
        const {read, ...content} = item;
        const contentKey = JSON.stringify(content);
        const existing = itemNodes.get(item.id);
        const cached = leaving.has(existing?.node) ? null : existing;
        if (cached?.key === contentKey) {
          const unreadChanged = cached.node.dataset.unread !== String(!read);
          cached.node.dataset.unread = String(!read);
          cached.readButton.hidden = read;
          if (unreadChanged) {
            gsap?.killTweensOf(cached.unread);
            if (animate && read) {
              gsap.to(cached.unread, {
                autoAlpha: 0, scale: 0.45, duration: 0.17, ease: 'power2.out',
                onComplete: () => {
                  cached.unread.hidden = true;
                  gsap.set(cached.unread, {clearProps: 'opacity,visibility,transform'});
                }
              });
            } else {
              gsap?.set(cached.unread, {clearProps: 'opacity,visibility,transform'});
              cached.unread.hidden = read;
            }
          }
          return cached.node;
        }
        const meta = itemInfo(item);
        const go = () => {
          void markRead(item.id);
          if (item.href) {
            const dest = item.href.replace(/^#/, '');
            close(false, () => navigate(dest));
          }
        };

        const unread = el('span', {class: 'notify-unread-dot', hidden: read, 'aria-label': '未读'});
        const readButton = el('button', {
          type: 'button',
          class: 'notify-row-tool',
          'aria-label': '将此通知标为已读',
          title: '标为已读',
          hidden: read,
          onclick: () => { void markRead(item.id); }
        }, icon('check'));
        const removeButton = el('button', {
          type: 'button',
          class: 'notify-row-tool',
          'aria-label': '删除此条通知',
          title: '删除',
          onclick: async () => {
            if (removeButton.hasAttribute('aria-disabled')) return;
            removeButton.setAttribute('aria-disabled', 'true');
            try { await dismissItem(item.id); }
            finally { removeButton.removeAttribute('aria-disabled'); }
          }
        }, icon('trash'));

        const actionBar = el('div', {class: 'notify-item-actions'});
        if (item.code) {
          actionBar.append(copyButton(item.code, '复制验证码', () => { void markRead(item.id); }));
        } else if (item.category === 'call' && item.phone && item.phone !== '未知号码') {
          actionBar.append(copyButton(item.phone, '复制号码'));
        }
        const node = el('article', {class: 'notify-item', 'data-unread': String(!read), 'data-id': String(item.id)},
          el('span', {class: 'notify-cat-tile', 'data-cat': item.category}, icon(meta.glyph)),
          el('div', {class: 'notify-item-content'},
            el('div', {class: 'notify-item-headline'},
              unread, el('strong', {class: 'notify-item-title'}, item.title)),
            el('div', {class: 'notify-item-time'}, eventTime(item)),
            el('p', {class: 'notify-item-body'}, item.body),
            actionBar.childElementCount ? actionBar : null
          ),
          el('div', {class: 'notify-row-controls'},
            el('div', {class: 'notify-row-tools'}, readButton, removeButton),
            item.href ? jumpArrow(meta.actionLabel, go) : null
          )
        );
        if (animate && !cached) entering.push(node);
        itemNodes.set(item.id, {key: contentKey, node, unread, readButton});
        return node;
      });

      const wanted = new Set(cards);
      for (const child of previous) {
        if (!wanted.has(child) && !leaving.has(child)) child.remove();
      }
      let position = listNode.firstElementChild;
      for (const card of cards) {
        while (leaving.has(position)) position = position.nextElementSibling;
        if (card === position) position = position.nextElementSibling;
        else listNode.insertBefore(card, position);
      }
      if (entering.length) {
        gsap.fromTo(entering, {autoAlpha: 0, y: -5}, {
          autoAlpha: 1, y: 0, duration: 0.2, ease: 'power2.out',
          clearProps: 'opacity,visibility,transform'
        });
      }
    }

    dialog.addEventListener('cancel', event => {
      event.preventDefault();
      close(true);
    });
    dialog.addEventListener('click', event => {
      if (event.target === dialog) {
        const rect = dialog.getBoundingClientRect();
        if (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom) {
          close(true);
        }
      }
    });

    renderList();
    document.body.append(dialog);
    dialog.showModal();
    closeBtn.focus({preventScroll: true});
    motion(true);
    void refreshStatus(true);
  }

  function settingsScreen() {
    void refreshStatus(true);

    let draft = {
      enabled: settings.enabled,
      popupEnabled: settings.popupEnabled,
      autoCloseSeconds: settings.autoCloseSeconds,
      categories: {...settings.categories}
    };
    let saving = false;

    const settingsNotice = operationNotice();
    const masterToggle = toggleSwitch('启用通知提醒');
    const popupToggle = toggleSwitch('屏幕实时小窗');
    const durationSelect = select('popup_duration', {
      '3': '3 秒自动关闭（默认）',
      '5': '5 秒自动关闭',
      '8': '8 秒自动关闭',
      '0': '仅手动关闭'
    }, String(draft.autoCloseSeconds));

    const categoryDefs = [
      ['wired', '网线插拔提醒', 'WAN / LAN 物理网口接入、拔出与协商速率变化'],
      ['sms', '收到短信提醒', '收到短信时提醒并提供验证码复制'],
      ['call', '收到通话提醒', '5G 模组检测到来电振铃与未接来电时即时提醒'],
      ['usb', 'USB 状态提醒', 'USB 插拔、上联状态和存储异常'],
      ['network', '网络与 SIM 状态提醒', '蜂窝、SIM 状态和主上联切换'],
      ['quota', '流量额度提醒', '接近或达到蜂窝日限额、月限额时提醒'],
      ['system', '系统状态提醒', '系统存储不足、设备或模组持续高温、看门狗重启与启动回退'],
      ['button', '机身按键提醒', '显示灯光切换结果和 WPS 配对状态'],
      ['update', '系统更新提醒', '每天设备本地时间 19:00 检查适用的新版本']
    ];

    const categoryRows = categoryDefs.map(([key, title, desc]) => {
      const sw = toggleSwitch(title);
      sw.addEventListener('click', () => {
        draft.categories[key] = !draft.categories[key];
        void persistSettings();
      });
      const row = el('div', {class: 'switch-row'},
        el('span', {class: 'switch-copy'}, el('strong', {}, title), el('small', {}, desc)),
        sw);
      return {key, sw, row};
    });

    const masterRow = el('div', {class: 'switch-row'},
      el('span', {class: 'setting-symbol', 'data-glyph': 'bell'}, icon('bell')),
      el('span', {class: 'switch-copy'},
        el('strong', {}, '通知提醒'),
        el('small', {}, '监听设备事件并汇总到页面顶部的通知中心')),
      masterToggle);

    const popupRow = el('div', {class: 'switch-row'},
      el('span', {class: 'switch-copy'},
        el('strong', {}, '屏幕实时小窗'),
        el('small', {}, '收到通知时弹出小窗。WPS 小窗随实际配对结束，其余小窗在悬停或聚焦时暂停关闭。')),
      popupToggle);

    const durationRow = el('div', {class: 'notify-duration-row'},
      el('span', {}, '小窗自动关闭'),
      durationSelect);

    const categoriesGroup = el('div', {}, ...categoryRows.map(c => c.row));

    const historyInfo = el('span', {class: 'hint'});
    const openCenterBtn = button('打开通知中心', () => openCenter(openCenterBtn), {icon: 'bell'});
    const clearHistoryBtn = button('清空历史通知', async () => {
      if (!items.length) return;
      const ok = confirm ? await confirm('清空历史通知', '确定清空通知中心内的所有历史记录吗？已保存的短信内容不会受影响。', '清空记录', true) : true;
      if (!ok) return;
      if (await clearAll()) notify?.('历史通知已清空。');
      paint();
    }, {icon: 'trash'});

    async function persistSettings() {
      draft.autoCloseSeconds = Number(durationSelect.value);
      saving = true;
      paint();
      settingsNotice.pending();
      try {
        const res = await request('notifications_action', {
          action: 'save_settings',
          payload: JSON.stringify(draft)
        });
        if (res) settingsNotice.success();
        else settingsNotice.clear();
      } catch (error) {
        draft = {...settings, categories: {...settings.categories}};
        durationSelect.value = String(draft.autoCloseSeconds);
        settingsNotice.show('error','设置失败',{detail:error?.message});
      } finally {
        saving = false;
        paint();
      }
    }

    function paint() {
      masterToggle.setAttribute('aria-checked', String(draft.enabled));
      masterToggle.setAttribute('aria-busy', String(saving));
      masterToggle.disabled = saving;
      popupToggle.setAttribute('aria-checked', String(draft.popupEnabled));
      popupToggle.setAttribute('aria-busy', String(saving && draft.enabled));
      popupToggle.disabled = saving || !draft.enabled;
      popupRow.classList.toggle('notify-settings-muted', !draft.enabled);
      durationRow.classList.toggle('notify-settings-muted', !draft.enabled || !draft.popupEnabled);
      durationSelect.disabled = saving || !draft.enabled || !draft.popupEnabled;
      durationSelect.syncChoiceControl?.();
      categoriesGroup.classList.toggle('notify-settings-muted', !draft.enabled);
      for (const entry of categoryRows) {
        entry.sw.setAttribute('aria-checked', String(draft.categories[entry.key]));
        entry.sw.setAttribute('aria-busy', String(saving && draft.enabled));
        entry.sw.disabled = saving || !draft.enabled;
      }
      historyInfo.textContent = items.length
        ? `当前共记录 ${items.length} 条历史通知（${unreadCount} 条未读）`
        : '当前暂无历史通知记录';
      clearHistoryBtn.disabled = items.length === 0;
    }

    masterToggle.addEventListener('click', () => {
      draft.enabled = !draft.enabled;
      void persistSettings();
    });
    popupToggle.addEventListener('click', () => {
      draft.popupEnabled = !draft.popupEnabled;
      void persistSettings();
    });
    durationSelect.addEventListener('change', () => {
      void persistSettings();
    });

    const page = settingsPage(
      card('实时小窗与提醒开关', masterRow, popupRow, durationRow,
        hint('开启后，无论在电脑端还是手机端浏览任何页面，顶部均可随时点开通知中心查看历史记录。')),
      card('提醒事件类型', categoriesGroup),
      card('通知历史',
        el('div', {class: 'notify-manage-actions'}, historyInfo, el('div', {class: 'actions'}, openCenterBtn, clearHistoryBtn)))
    );
    page.classList.add('notify-settings');
    enhanceControls(page);
    paint();

    activeSettingsSync = () => {
      if (!page.isConnected) {
        activeSettingsSync = null;
        return;
      }
      if (!saving) {
        draft = {
          enabled: settings.enabled,
          popupEnabled: settings.popupEnabled,
          autoCloseSeconds: settings.autoCloseSeconds,
          categories: {...settings.categories}
        };
        durationSelect.value = String(draft.autoCloseSeconds);
        paint();
      }
    };
    return page;
  }

  function resetSession() {
    syncGateway(null);
    sessionGeneration += 1;
    poll = null;
    pendingRequest = Promise.resolve();
    initialized = false;
    settings = {...DEFAULT_SETTINGS, categories: {...DEFAULT_SETTINGS.categories}};
    items = [];
    unreadCount = 0;
    baselineId = 0;
    lastRevision = 0;
    activeCenter?.finish(false);
    for (const id of [...livePopups.keys()]) dismissPopup(id, true);
    syncTriggers(false);
  }

  setInterval(() => {
    if (hasSession() && !document.hidden) void refreshStatus(false);
  }, POLL_MS);

  document.addEventListener('visibilitychange', () => {
    if (!document.hidden && hasSession()) void refreshStatus(false);
  });

  window.addEventListener('hashchange', () => {
    if (activeCenter && !activeCenter.closing) activeCenter.finish(false);
  });

  return {
    gatewayBanner,
    createTrigger,
    openCenter,
    settingsScreen,
    ingestOverview() {
      if (!initialized && hasSession()) void refreshStatus(true);
    },
    refresh: () => refreshStatus(true),
    summaryLabel(overviewData) {
      const snap = overviewData?.notifications;
      const enabled = snap ? snap.enabled !== false : settings.enabled;
      if (!enabled) return '已关闭';
      const unread = snap && Number.isFinite(Number(snap.unreadCount)) ? Number(snap.unreadCount) : unreadCount;
      return unread > 0 ? `${unread} 条未读` : '已开启';
    },
    resetSession
  };
}
