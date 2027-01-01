import {panelJob} from './panel.js';
import {feature,supports} from './features.js';
import {integratedProfile} from './display.js';
import {badge, button, el, field, hint, icon, passwordField} from './ui.js';
import {surfaceMotion} from './motion.js';
import {searchInput} from './search-input.js';

const shortTimeFmt = new Intl.DateTimeFormat('zh-CN', {hour: '2-digit', minute: '2-digit', hourCycle: 'h23'});
const monthDayFmt = new Intl.DateTimeFormat('zh-CN', {month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23'});
const fullDateFmt = new Intl.DateTimeFormat('zh-CN', {year: 'numeric', month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23'});

function msgTimeMs(msg) {
  if (Number.isFinite(msg.timestampMs)) return msg.timestampMs;
  const parsed = Date.parse(msg.timestamp || '');
  return Number.isFinite(parsed) ? parsed : NaN;
}

function formatRowTime(msg, now, yesterdayStr) {
  const ms = msgTimeMs(msg);
  if (!Number.isFinite(ms)) return '';
  const d = new Date(ms);
  const dayStr = d.toDateString();
  if (dayStr === now.toDateString()) return shortTimeFmt.format(d);
  if (dayStr === yesterdayStr) return '昨天 ' + shortTimeFmt.format(d);
  if (d.getFullYear() === now.getFullYear()) return monthDayFmt.format(d);
  return fullDateFmt.format(d);
}

function formatFullTime(msg) {
  const ms = msgTimeMs(msg);
  if (Number.isFinite(ms)) return fullDateFmt.format(new Date(ms));
  return msg.timestamp ? String(msg.timestamp) : '时间未记录';
}

function msgBox(msg) {
  if (msg.box === 'outbox' || msg.direction === 'outgoing') return 'outbox';
  return 'inbox';
}

function msgKey(msg, index) {
  const ids = Array.isArray(msg.ids) && msg.ids.length ? msg.ids.join(',') : String(msg.id ?? index);
  return msgBox(msg) + ':' + ids;
}

function msgDeleteIds(msg) {
  const ids = msg.deleteIds ?? msg.ids;
  const raw = Array.isArray(ids) && ids.length ? ids : (msg.id != null ? [msg.id] : []);
  return raw.map(v => String(v).trim()).filter(Boolean);
}

export function smsPage(modem, section, capabilities, route, {
  outlet, apply, confirm, panelRead, runPanel, call, fail, notify, syncSmsHeading, draftsByModem
}) {
  async function smsCall(method,args){
    const reply=await call(method,args);
    if(!reply?.job)return reply;
    const result=await panelJob(reply);
    if(method==='sms_list')return call(method,{section});
    return result;
  }
  const canSend = !!section && !!capabilities?.smsSend && (!feature('swrt') || supports('sms_send'));
  const canDelete = !!section && supports('sms_delete') && (!feature('swrt') || capabilities?.smsDelete === true);
  if (!draftsByModem.has(modem)) draftsByModem.set(modem, new Map());
  const modemDrafts = draftsByModem.get(modem);

  // State: ONLY 'inbox' (default) and 'outbox'
  let activeBox = 'inbox';
  let mobileView = 'list';
  let composeOrigin = 'list';
  let composing = false;
  let batchMode = false;
  const batchSelected = new Set();

  let allMessages = [];
  let selectedKey = null;
  let loaded = false;
  let reading = false;
  let refreshing = false;
  let sending = false;
  let readError = '';
  let unparsedCount = 0;
  let storageFull = false;
  let disposed = false;
  let readSeq = 0;
  let deleting = false;
  let syncedRevision = null;
  let lastData = '';
  let lastRead = 0;
  function autoRead(event) {
    if (disposed || document.hidden || sending || deleting || refreshing || reading || composing || batchMode) return;
    if (event.type === 'sios-inbox' && syncedRevision === event.detail && loaded && !readError) return;
    if (event.type === 'sios-inbox' && readError && Date.now() - lastRead < 10000) return;
    void loadMessages(false, null, true);
  }

  const listStatus = el('p', {class: 'sms-status-note', role: 'status', hidden: true});
  const composeStatus = outlet();

  // 1. Segmented Tabs: 收件箱 (default) & 发件箱
  const inboxCountEl = el('span', {class: 'sms-box-count', hidden: true});
  const outboxCountEl = el('span', {class: 'sms-box-count', hidden: true});
  const inboxTab = el('button', {
    type: 'button',
    'aria-pressed': 'true',
    onclick: () => switchBox('inbox')
  }, '收件箱', inboxCountEl);
  const outboxTab = el('button', {
    type: 'button',
    'aria-pressed': 'false',
    onclick: () => switchBox('outbox')
  }, '发件箱', outboxCountEl);
  const boxTabs = el('div', {class: 'client-scopes sms-box-tabs', role: 'group', 'aria-label': '信箱切换'}, inboxTab, outboxTab);

  // 2. Toolbar & Search
  const refreshBtn = button('', () => void manualRefresh(), {icon: 'refresh-cw'});
  refreshBtn.classList.add('sms-refresh');
  refreshBtn.setAttribute('aria-label', '刷新短信');
  refreshBtn.title = '刷新短信';
  const selectToggleBtn = button('多选', () => toggleBatchMode(!batchMode));
  const composeBtn = button('', () => openCompose(''), {primary: true, icon: 'square-pen'});
  composeBtn.setAttribute('aria-label', '写短信');
  composeBtn.title = '写短信';
  composeBtn.append(el('span', {class: 'sms-compose-label'}, '写短信'));

  const {root: searchRoot, input: searchField} = searchInput('搜索短信', '搜索短信', '清除搜索');
  const searchWrap = el('div', {class: 'sms-search-wrap', role: 'search'}, searchRoot);
  searchField.addEventListener('input', () => renderAll());

  // 3. Batch Selection Bar
  const batchInfo = el('span', {class: 'sms-batch-info'}, '已选 0 条');
  const batchAllBtn = button('全选', () => toggleSelectAllVisible());
  const batchDeleteBtn = button('删除所选', () => void deleteBatchSelected(), {danger: true});
  const batchDoneBtn = button('完成', () => toggleBatchMode(false));
  const batchBar = el('div', {class: 'sms-batch-bar', hidden: true},
    batchInfo,
    el('div', {class: 'sms-action-group'}, batchAllBtn, batchDeleteBtn, batchDoneBtn)
  );

  const itemsContainer = el('div', {class: 'sms-items', role: 'list', 'aria-label': '短信列表'});

  const toolbar = el('div', {class: 'sms-toolbar'},
    boxTabs,
    el('div', {class: 'sms-toolbar-tools'}, searchWrap,
      el('div', {class: 'sms-action-bar'}, refreshBtn, integratedProfile() || feature('swrt') && capabilities.smsForward ? button('短信转发', () => smsForwardDialog(smsCall, confirm)) : null, selectToggleBtn, canSend ? composeBtn : null)),
    batchBar, listStatus
  );
  const listCard = el('section', {class: 'sms-panel-card sms-list-card', 'aria-label': '短信信箱'}, itemsContainer);

  // 4. Right / Detail & Compose Card
  const detailPane = el('div', {class: 'sms-message-detail'});
  const composePane = el('div', {class: 'sms-compose-pane', hidden: true});
  const detailCard = el('section', {class: 'sms-panel-card sms-detail-card', 'aria-label': '短信详情与编写'},
    detailPane,
    composePane
  );

  // Compose Form Elements
  const savedDraft = modemDrafts.get('__compose__');
  const recipientInput = el('input', {
    type: 'tel',
    maxlength: 21,
    required: true,
    autocomplete: 'off',
    placeholder: '输入收件人手机号码（如 10086 或 +86138…）',
    value: savedDraft?.recipient || ''
  });
  const contentInput = el('textarea', {
    rows: 4,
    maxlength: 320,
    required: true,
    placeholder: '输入要发送的短信内容（1 至 160 个字符）'
  }, savedDraft?.body || '');
  if (savedDraft?.body) contentInput.value = savedDraft.body;

  const charCounter = el('span', {class: 'sms-char-counter'}, '0 / 160');
  const cancelComposeBtn = button('取消', () => closeCompose());
  const submitSendBtn = button('发送短信', () => {}, {primary: true, submit: true});
  const composeBackBtn = button('返回列表', () => closeCompose(), {icon: 'chevron-right'});
  composeBackBtn.classList.add('sms-mobile-back');

  const validPhone = val => /^\+?\d{1,20}$/.test(val.trim());

  function syncDraftAndComposeState() {
    const rec = recipientInput.value;
    const txt = contentInput.value;
    const len = Array.from(txt).length;
    charCounter.textContent = len + ' / 160';
    charCounter.dataset.over = String(len > 160);
    contentInput.setCustomValidity(len > 160 ? '单次发送最多支持 160 个字符。' : '');
    submitSendBtn.disabled = !canSend || sending || refreshing || !validPhone(rec) || !txt.trim() || len > 160;
    if (rec.trim() || txt) {
      modemDrafts.set('__compose__', {recipient: rec, body: txt});
    } else {
      modemDrafts.delete('__compose__');
    }
  }

  recipientInput.addEventListener('input', syncDraftAndComposeState);
  contentInput.addEventListener('input', syncDraftAndComposeState);

  const composeForm = el('form', {
    class: 'settings-form sms-compose-form',
    novalidate: true,
    onsubmit: event => {
      event.preventDefault();
      if (!composing || !canSend || sending || refreshing || confirming) return;
      const phone = recipientInput.value.trim();
      const content = contentInput.value;
      const len = Array.from(content).length;
      if (!validPhone(phone) || !content.trim() || len > 160) {
        notify('请填写有效收件号码与 1 至 160 个字符的短信内容。');
        return;
      }
      void apply(submitSendBtn, composeStatus, async () => {
        confirming = true;
        try {
          if (!await confirm('发送短信', '短信将发送至 ' + phone + '，可能产生运营商通信费用。', '确认发送') || disposed || !composing) return;
        } finally {
          confirming = false;
        }
        sending = true;
        dismiss.disabled = true;
        recipientInput.disabled = contentInput.disabled = cancelComposeBtn.disabled = refreshBtn.disabled = true;
        syncDraftAndComposeState();
        try {
          const sent = await smsCall('sms_send', {section, recipient: phone, content});
          recipientInput.value = '';
          contentInput.value = '';
          modemDrafts.delete('__compose__');
          composeStatus.textContent = '';
          composing = false;
          activeBox = 'outbox';
          await loadMessages(false, sent?.id ? 'outbox:' + sent.id : null);
          mobileView = selectedKey ? 'detail' : 'list';
          renderAll();
          notify(feature('swrt')?'短信发送完成。':'短信已发送并存入发件箱。');
        } finally {
          sending = false;
          dismiss.disabled = false;
          recipientInput.disabled = contentInput.disabled = cancelComposeBtn.disabled = refreshBtn.disabled = false;
          syncDraftAndComposeState();
        }
      });
    }
  },
    el('div', {class: 'sms-compose-fields'},
      field('收件号码', recipientInput),
      field('短信内容', contentInput)
    ),
    el('div', {class: 'sms-compose-footer'},
      composeStatus, charCounter,
      el('div', {class: 'sms-compose-buttons'}, cancelComposeBtn, submitSendBtn)
    )
  );

  composePane.append(
    el('div', {class: 'sms-detail-head'},
      el('div', {class: 'sms-detail-title-wrap'},
        el('div', {class: 'sms-detail-title-line'},
          el('h2', {class: 'sms-detail-title'}, '写新短信'))),
      composeBackBtn
    ),
    canSend ? composeForm : hint('当前模组暂不支持发送短信。')
  );

  const workspace = el('div', {
    class: 'stack settings-page sms-mail-page',
    'data-operation': 'sms:' + modem,
    'data-mobile-view': 'list'
  }, toolbar, listCard, detailCard);

  // Keep one form and one draft when the viewport crosses the breakpoint.
  const desktop = matchMedia('(min-width: 768px)');
  let confirming = false;
  const dismiss = el('button', {type:'button', onclick:closeCompose}, '关闭');
  const composer = el('dialog', {class:'sms-editor', 'aria-label':'写新短信'},
    el('header', {class:'dialog-header'}, icon('square-pen'), el('h2', {}, '写新短信'), dismiss));
  const transition = surfaceMotion(composer, 'dialog');
  composer.addEventListener('cancel', event => { event.preventDefault(); closeCompose(); });

  function restoreInline() {
    transition.cancel();
    if (composer.open) composer.close();
    composer.remove();
    composePane.append(composeForm);
    composeStatus.after(charCounter);
  }

  function syncComposer() {
    if (composing && desktop.matches && workspace.isConnected) {
      if (composer.open) return;
      workspace.append(composer);
      composer.append(composeForm);
      contentInput.after(charCounter);
      composer.showModal();
    } else if (composer.open && !composer.hasAttribute('data-dialog-closing')) {
      if (composing) restoreInline();
      else transition(false, restoreInline);
    }
  }

  function resizeComposer() {
    if (!composing) return;
    const focus = document.activeElement;
    renderAll();
    if (composeForm.contains(focus)) focus.focus({preventScroll:true});
  }

  async function copyText(text, label = '已复制到剪贴板。') {
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(text);
      } else {
        const buf = el('textarea', {class: 'copy-buffer'}, text);
        document.body.append(buf);
        buf.select();
        const ok = document.execCommand('copy');
        buf.remove();
        if (!ok) throw new Error();
      }
      notify(label);
    } catch {
      notify('浏览器未能自动复制，请长按或选中文字复制。');
    }
  }

  function filteredMessages(box) {
    const query = searchField.value.trim().toLocaleLowerCase();
    return allMessages.filter(item => {
      if (item._box !== box) return false;
      if (!query) return true;
      return (item.phone || '').toLocaleLowerCase().includes(query)
        || (item.content || '').toLocaleLowerCase().includes(query)
        || (item.code || '').toLocaleLowerCase().includes(query);
    });
  }

  function switchBox(nextBox) {
    if (sending || activeBox === nextBox && !composing && mobileView === 'list') return;
    activeBox = nextBox;
    composing = false;
    batchSelected.clear();
    const visible = filteredMessages(activeBox);
    selectedKey = visible[0]?._key || null;
    mobileView = 'list';
    renderAll();
  }

  function openCompose(prefillPhone = '') {
    if (!canSend || sending) return;
    if (!composing) composeOrigin = mobileView;
    composing = true;
    if (prefillPhone) {
      recipientInput.value = prefillPhone;
    }
    composeStatus.textContent = '';
    syncDraftAndComposeState();
    renderAll();
    requestAnimationFrame(() => {
      (recipientInput.value ? contentInput : recipientInput).focus({preventScroll: true});
    });
  }

  function closeCompose() {
    if (!composing || confirming || sending) return;
    composing = false;
    mobileView = composeOrigin;
    const visible = filteredMessages(activeBox);
    if (!selectedKey || !visible.some(m => m._key === selectedKey)) {
      selectedKey = visible[0]?._key || null;
    }
    renderAll();
  }

  function toggleBatchMode(on) {
    batchMode = !!on;
    batchSelected.clear();
    renderAll();
  }

  function toggleSelectAllVisible() {
    const visible = filteredMessages(activeBox);
    const allChecked = visible.length > 0 && visible.every(m => batchSelected.has(m._key));
    if (allChecked) {
      for (const m of visible) batchSelected.delete(m._key);
    } else {
      for (const m of visible) batchSelected.add(m._key);
    }
    renderAll();
  }

  async function deleteRecords(records) {
    if (!canDelete || sending || refreshing || !records.length) return false;
    const ids = [...new Set(records.flatMap(msgDeleteIds))];
    if (!ids.length) return false;
    const boxName = activeBox === 'outbox' ? '发件箱' : '收件箱';
    const ok = await confirm(
      '删除短信',
      '确认从' + boxName + '永久删除' + (records.length > 1 ? '所选 ' + records.length + ' 条' : '该条') + '短信吗？删除后无法恢复。',
      '确认删除',
      true
    );
    if (!ok) return false;
    try {
      deleting = true;
      const res = feature('swrt')?{}:await smsCall('sms_delete',{section,ids:ids.join(',')});
      if(feature('swrt'))for(const id of ids)await smsCall('sms_delete',{section,ids:String(id)});
      const hasFailed = Array.isArray(res?.failed) && res.failed.length > 0;
      notify(hasFailed ? '部分短信未能删除，请点击刷新重试。' : '短信已删除。');
      if (!hasFailed) storageFull = false;
      batchSelected.clear();
      if (batchMode) batchMode = false;
      await loadMessages(false);
      mobileView = 'list';
      renderAll();
      return !hasFailed;
    } catch (err) {
      notify(err.message || '删除短信失败。');
      return false;
    } finally {
      deleting = false;
    }
  }

  async function deleteBatchSelected() {
    const visible = filteredMessages(activeBox).filter(m => batchSelected.has(m._key));
    await deleteRecords(visible);
  }

  function renderDetail(visible) {
    if (composing && composer.open) { composePane.hidden = true; detailPane.hidden = false; return; }
    composePane.hidden = !composing;
    detailPane.hidden = composing;
    if (composing) {
      syncDraftAndComposeState();
      return;
    }

    const current = visible.find(m => m._key === selectedKey) || null;
    if (!current) {
      detailPane.replaceChildren();
      return;
    }

    const isOut = current._box === 'outbox';
    const phoneText = current.phone || '未知号码';
    const backLabel = isOut ? '返回发件箱' : '返回收件箱';
    const mobileBackBtn = button(backLabel, () => {
      mobileView = 'list';
      renderAll();
      (itemsContainer.querySelector('[aria-current=true]') || searchField).focus({preventScroll: true});
    }, {icon: 'chevron-right'});
    mobileBackBtn.classList.add('sms-mobile-back');

    const segBadge = Number(current.segments) > 1 ? badge('长短信 ' + current.segments + ' 段', 'neutral') : null;

    const head = el('div', {class: 'sms-detail-head'},
      el('div', {class: 'sms-detail-title-wrap'},
        el('div', {class: 'sms-detail-title-line'},
          el('h2', {class: 'sms-detail-title'}, phoneText),
          segBadge
        ),
        el('span', {class: 'sms-detail-meta'}, (isOut ? '收件人' : '发件人') + ' · ' + formatFullTime(current))
      ),
      mobileBackBtn
    );

    const otpBanner = current.code
      ? el('div', {class: 'sms-otp-banner'},
          el('div', {class: 'sms-otp-copy'},
            el('small', {}, '识别到验证码'),
            el('strong', {}, current.code)
          ),
          button('复制验证码', () => void copyText(current.code, '验证码 ' + current.code + ' 已复制。'), {primary: true, icon: 'copy'})
        )
      : null;

    const bodyBox = el('div', {class: 'sms-detail-content', 'data-outgoing': isOut}, current.content || '（空内容）');

    const copyBodyBtn = button('复制内容', () => void copyText(current.content || '', '短信正文已复制。'), {icon: 'copy'});
    const copyPhoneBtn = current.phone ? button('复制号码', () => void copyText(current.phone, '号码已复制。')) : null;
    const replyBtn = canSend && current.phone
      ? button(isOut ? '再次发送' : '回复', () => openCompose(current.phone), {icon: 'square-pen'})
      : null;
    const delBtn = canDelete && msgDeleteIds(current).length
      ? button('删除短信', () => void deleteRecords([current]), {danger: true})
      : null;

    const actions = el('div', {class: 'actions sms-detail-actions'},
      copyPhoneBtn,
      copyBodyBtn,
      replyBtn,
      delBtn
    );

    detailPane.replaceChildren(head, el('div', {class: 'sms-message-area'}, bodyBox, otpBanner), actions);
  }

  function renderAll() {
    const inboxAll = allMessages.filter(m => m._box === 'inbox');
    const outboxAll = allMessages.filter(m => m._box === 'outbox');
    inboxCountEl.textContent = String(inboxAll.length);
    outboxCountEl.textContent = String(outboxAll.length);
    inboxCountEl.hidden = !inboxAll.length;
    outboxCountEl.hidden = !outboxAll.length;
    inboxTab.setAttribute('aria-pressed', String(activeBox === 'inbox'));
    outboxTab.setAttribute('aria-pressed', String(activeBox === 'outbox'));

    const visible = filteredMessages(activeBox);
    selectToggleBtn.hidden = !canDelete || visible.length === 0;
    selectToggleBtn.textContent = batchMode ? '取消多选' : '多选';
    batchBar.hidden = !batchMode || visible.length === 0;
    if (batchMode) {
      const count = visible.filter(m => batchSelected.has(m._key)).length;
      batchInfo.textContent = '已选 ' + count + ' 条';
      batchDeleteBtn.disabled = count === 0;
      batchAllBtn.textContent = (visible.length > 0 && count === visible.length) ? '取消全选' : '全选';
    }

    if (readError) {
      listStatus.hidden = false;
      listStatus.className = 'sms-status-note error';
      listStatus.textContent = readError;
    } else if (storageFull && activeBox === 'inbox') {
      listStatus.hidden = false;
      listStatus.className = 'sms-status-note';
      listStatus.textContent = '短信存储已满，请备份后删除不需要的短信，再刷新收件箱。';
    } else if (unparsedCount > 0 && activeBox === 'inbox') {
      listStatus.hidden = false;
      listStatus.className = 'sms-status-note';
      listStatus.textContent = '提示：模组中有 ' + unparsedCount + ' 条短信未能读取或解析。';
    } else {
      listStatus.hidden = true;
      listStatus.textContent = '';
    }

    if (!composing && (!selectedKey || !visible.some(m => m._key === selectedKey))) {
      selectedKey = visible[0]?._key || null;
    }

    if (!visible.length && mobileView === 'detail') mobileView = 'list';
    syncComposer();
    const inline = composing && !composer.open;
    workspace.dataset.mobileView = inline ? 'compose' : mobileView;
    workspace.toggleAttribute('data-split', visible.length > 0);
    workspace.toggleAttribute('data-composing', inline);
    detailCard.hidden = !inline && !visible.length;
    listCard.hidden = inline && !visible.length;

    const now = new Date();
    const yest = new Date(now);
    yest.setDate(now.getDate() - 1);
    const yesterdayStr = yest.toDateString();

    if (!visible.length) {
      const hasQuery = !!searchField.value.trim();
      const emptyTitle = reading ? '正在同步短信…'
        : readError ? '短信暂时无法读取'
        : hasQuery ? '未找到匹配的短信'
        : activeBox === 'outbox' ? '发件箱为空' : '收件箱为空';
      itemsContainer.replaceChildren(el('div', {class: 'sms-empty-box', role: 'status'},
        icon('message-square'), el('p', {}, emptyTitle)
      ));
    } else {
      itemsContainer.replaceChildren(...visible.map(msg => {
        const isSelected = !composing && msg._key === selectedKey;
        const checkbox = batchMode
          ? el('input', {
              type: 'checkbox',
              class: 'sms-row-check',
              checked: batchSelected.has(msg._key),
              'aria-label': '选择短信',
              onclick: e => e.stopPropagation(),
              onchange: e => {
                if (e.target.checked) batchSelected.add(msg._key);
                else batchSelected.delete(msg._key);
                renderAll();
              }
            })
          : null;
        if (checkbox) checkbox.checked = batchSelected.has(msg._key);

        const row = el('div', {
          class: 'sms-row',
          role: 'listitem',
          'data-active': String(isSelected)
        }, checkbox, el('button', {
          type: 'button',
          class: 'sms-row-button',
          'aria-current': !batchMode && isSelected ? 'true' : null,
          onclick: event => {
            if (batchMode) {
              if (batchSelected.has(msg._key)) batchSelected.delete(msg._key);
              else batchSelected.add(msg._key);
            } else {
              composing = false;
              selectedKey = msg._key;
              mobileView = 'detail';
            }
            renderAll();
            const back = detailPane.querySelector('.sms-mobile-back');
            if (!batchMode && back?.getClientRects().length) back.focus();
            else if (event.detail === 0) itemsContainer.querySelector('[aria-current=true]')?.focus({preventScroll:true});
          }
        },
          el('span', {class: 'sms-avatar'}, icon('message-square')),
          el('span', {class: 'sms-row-body'},
            el('span', {class: 'sms-row-head'},
              el('strong', {class: 'sms-row-phone'}, msg.phone || '未知号码'),
              el('time', {class: 'sms-row-time'}, formatRowTime(msg, now, yesterdayStr))
            ),
            el('span', {class: 'sms-row-snippet'}, msg.content || '（空内容）'),
            msg.code ? el('span', {class: 'sms-row-code'}, '验证码 ' + msg.code) : null
          )
        ));
        return row;
      }));
    }

    renderDetail(visible);
  }

  function applyRoutePhoneFocus(targetPhone) {
    if (!targetPhone) return;
    const match = allMessages.find(m => m._box === 'inbox' && m.phone === targetPhone)
      || allMessages.find(m => m.phone === targetPhone);
    if (match) {
      activeBox = match._box;
      composing = false;
      selectedKey = match._key;
      mobileView = 'detail';
    }
  }

  async function loadMessages(forceRefresh = false, preferredKey = null, background = false) {
    lastRead = Date.now();
    const seq = ++readSeq;
    reading = true;
    if (!loaded) renderAll();
    try {
      const data = section
        ? await smsCall('sms_list', forceRefresh ? {section, refresh: true} : {section})
        : await panelRead('sms_list', {modem, ...(forceRefresh ? {force: true} : {})});
      if (disposed || seq !== readSeq) return;
      if (!Array.isArray(data?.messages) || data.loaded === false || data.stale)
        throw new Error('收件箱暂未同步，请稍后重试。');
      const rawList = data.messages;
      storageFull = data.storageFull === true;
      const signature = JSON.stringify([rawList, data.unparsed]);
      syncedRevision = data.smsRevision;
      if (background && signature === lastData && !readError) {
        reading = false;
        return;
      }
      lastData = signature;
      const decorated = rawList.map((m, idx) => ({
        ...m,
        _box: msgBox(m),
        _key: msgKey(m, idx),
        _sortMs: msgTimeMs(m),
        _order: idx
      }));
      // Sort newest first
      decorated.sort((a, b) => {
        const aFin = Number.isFinite(a._sortMs);
        const bFin = Number.isFinite(b._sortMs);
        if (aFin && bFin && b._sortMs !== a._sortMs) return b._sortMs - a._sortMs;
        return b._order - a._order;
      });
      allMessages = decorated;
      unparsedCount = Number(data?.unparsed) || 0;
      loaded = true;
      reading = false;
      readError = '';

      if (preferredKey && allMessages.some(m => m._key === preferredKey)) {
        selectedKey = preferredKey;
      } else {
        const focusPhone = route?.thread || route?.params?.get?.('phone');
        if (focusPhone) {
          applyRoutePhoneFocus(focusPhone);
        } else {
          const visible = filteredMessages(activeBox);
          if (!selectedKey || !visible.some(m => m._key === selectedKey)) {
            selectedKey = visible[0]?._key || null;
          }
        }
      }
      renderAll();
    } catch (err) {
      if (disposed || seq !== readSeq) return;
      reading = false;
      readError = err?.message || '暂时无法读取短信。';
      renderAll();
      if (forceRefresh) throw err;
      if (!background) fail?.(err);
    }
  }

  async function manualRefresh() {
    if (sending || refreshing) return;
    refreshing = true;
    refreshBtn.disabled = true;
    syncDraftAndComposeState();
    try {
      if (!integratedProfile() && !section) {
        await runPanel('sms_refresh', {modem});
        await loadMessages(false);
      } else {
        await loadMessages(true);
      }
      if (!disposed) notify(storageFull ? '短信存储已满，可能无法接收新短信。' : unparsedCount ? '部分短信未能读取或解析，请稍后重试。' : '短信已同步至最新状态。');
    } catch (err) {
      notify(err?.message || '刷新短信失败。');
    } finally {
      refreshing = false;
      refreshBtn.disabled = false;
      syncDraftAndComposeState();
    }
  }

  workspace.currentThread = route?.thread ?? null;
  workspace.refreshCurrent = () => manualRefresh();
  workspace.setThread = next => {
    route = next;
    workspace.currentThread = next?.thread ?? null;
    if (next?.thread) {
      applyRoutePhoneFocus(next.thread);
    } else {
      mobileView = 'list';
    }
    renderAll();
    syncSmsHeading?.();
    return true;
  };
  workspace.mount = () => {
    disposed = false;
    desktop.addEventListener('change', resizeComposer);
    if (!integratedProfile()) return;
    window.addEventListener('sios-inbox', autoRead);
    document.addEventListener('visibilitychange', autoRead);
  };
  workspace.dispose = () => {
    disposed = true;
    desktop.removeEventListener('change', resizeComposer);
    if (composer.open) restoreInline();
    window.removeEventListener('sios-inbox', autoRead);
    document.removeEventListener('visibilitychange', autoRead);
  };

  syncDraftAndComposeState();
  renderAll();
  void loadMessages(false);
  return workspace;
}

async function smsForwardDialog(call, confirm) {
  if (document.querySelector('#sms-forward')) return;

  const status = el('p', {class:'sms-forward-status', role:'status'}, '正在读取设置…');
  const key = el('input', {type:'password', name:'pushplus_token', 'aria-label':'PushPlus 密钥',
    autocomplete:'new-password', spellcheck:'false', maxlength:'128', placeholder:'输入 PushPlus Token'});
  const secret = passwordField(key, '显示或隐藏密钥');
  let enabled = false;
  let saving = false;
  let current;
  function setEnabled(value) {
    enabled = value;
    toggle.setAttribute('aria-checked', String(value));
  }
  const toggle = el('button', {type:'button', class:'ios-switch', role:'switch',
    'aria-labelledby':'sms-forward-switch-label', 'aria-checked':'false', onclick:()=>setEnabled(!enabled)},
    el('span', {class:'switch-track', 'aria-hidden':'true'}, el('span')));
  const clear = button('清除密钥', () => save(true), {danger:true});
  const cancel = button('取消', () => dialog.close());
  const submit = button('保存', null, {primary:true, submit:true});
  const form = el('form', {class:'sms-forward-form dialog-frame', onsubmit:event => {
    event.preventDefault();
    void save(false);
  }},
    el('header', {class:'dialog-header'}, el('h2', {id:'sms-forward-title'}, '短信转发')),
    el('div', {class:'sms-forward-fields dialog-body'}, status,
      el('div', {class:'switch-row'}, el('strong', {id:'sms-forward-switch-label'}, '转发新短信到微信'), toggle),
      el('label', {class:'sms-forward-label', for:'sms-forward-token'}, 'PushPlus 密钥'),
      secret,
      hint('开启后，新收到的短信号码、正文和验证码会通过 PushPlus 发往绑定的微信。')),
    el('div', {class:'actions dialog-footer'}, clear, cancel, submit));
  key.id = 'sms-forward-token';
  const dialog = el('dialog', {id:'sms-forward', 'aria-labelledby':'sms-forward-title'}, form);
  document.body.append(dialog);
  dialog.addEventListener('cancel', event => { if (saving) event.preventDefault(); });
  dialog.addEventListener('close', () => { key.value = ''; dialog.remove(); });
  clear.hidden = true;
  cancel.autofocus = true;
  setLocked(true);
  dialog.showModal();

  function setLocked(locked) {
    key.disabled = toggle.disabled = submit.disabled = clear.disabled = locked;
    secret.querySelector('button').disabled = locked;
  }
  let testTimer;
  dialog.addEventListener('close', () => clearTimeout(testTimer));
  const testMessages = {
    pending:'密钥已保存，等待提交测试通知…',
    sending:'正在向 PushPlus 提交测试通知…',
    accepted:'PushPlus 已接受测试通知，请查看微信。',
    rejected:'PushPlus 拒绝了测试通知，请核对密钥。',
    unknown:'未能确认测试结果，请先查看微信是否收到。',
    unavailable:'密钥已保存，测试通知未能排队。'
  };

  function showTest(result) {
    if (!dialog.open || !testMessages[result]) return;
    status.textContent = testMessages[result];
    if (result !== 'pending' && result !== 'sending') return;
    testTimer = setTimeout(async () => {
      if (!dialog.open || saving) return;
      try {
        const data = await call('sms_forward_settings');
        showTest(data.test || 'pending');
      } catch {
        showTest('unknown');
      }
    }, 1500);
  }

  try {
    current = await call('sms_forward_settings');
    setEnabled(current.enabled);
    clear.hidden = !current.tokenSet;
    if (current.tokenSet) key.placeholder = '已保存，留空保留原密钥';
    const rt = current.runtime || {};
    if (!current.enabled) status.textContent = '未开启';
    else if (rt.state === 'starting') status.textContent = '已开启，正在初始化';
    else if (rt.state === 'waiting') status.textContent = '等待短信通道恢复';
    else status.textContent = `已提交 ${rt.accepted || 0} 条 · 失败 ${rt.rejected || 0} 条 · 结果未知 ${rt.unknown || 0} 条`;
    setLocked(false);
    showTest(current.test);
  } catch (error) {
    status.textContent = error.message;
    status.dataset.error = 'true';
  }

  key.addEventListener('input', () => { if (!current.tokenSet) setEnabled(!!key.value.trim()); });
  async function save(remove) {
    if (!current || saving) return;
    const token = remove ? '' : key.value.trim();
    if (!remove && (token || (enabled && !current.tokenSet)) && !/^[a-zA-Z0-9_-]{16,128}$/.test(token)) {
      status.textContent = '请输入有效的 PushPlus 密钥。';
      status.dataset.error = 'true';
      key.focus();
      return;
    }
    if (remove && !await confirm('清除 PushPlus 密钥', '清除后，短信转发会关闭。', '清除密钥', true, dialog)) return;
    if (!dialog.open || saving) return;
    saving = true;
    clearTimeout(testTimer);
    setLocked(true);
    cancel.disabled = true;
    delete status.dataset.error;
    status.textContent = '正在保存…';
    try {
      const result = await call('sms_forward_configure', {enabled:!remove && enabled, token, clearToken:remove});
      if (!token || !result.test) {
        dialog.close();
        return;
      }
      current = result;
      key.value = '';
      key.placeholder = '已保存，留空保留原密钥';
      clear.hidden = false;
      saving = false;
      setLocked(false);
      cancel.disabled = false;
      cancel.textContent = '关闭';
      showTest(result.test);
    } catch (error) {
      status.textContent = error.message;
      status.dataset.error = 'true';
      saving = false;
      setLocked(false);
      cancel.disabled = false;
    }
  }
}
