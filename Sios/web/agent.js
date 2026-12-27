import {badge, button, card, el, field, hint, passwordField, select, settingsPage, statusList} from './ui.js';
import {operationNotice} from './operation-notice.js';

const providers = {deepseek: 'DeepSeek', openai: 'OpenAI', anthropic: 'Anthropic', custom: '自定义接入'};
const urls = {deepseek: 'https://api.deepseek.com', openai: 'https://api.openai.com/v1', anthropic: 'https://api.anthropic.com/v1', custom: ''};
const defaultFormats = {deepseek: 'chat', openai: 'responses', anthropic: 'messages', custom: 'chat'};
const formats = {chat: 'OpenAI · Chat Completions', responses: 'OpenAI · Responses', messages: 'Anthropic · Messages'};

const thinkingOptions = {
  off: '关闭思考（极速直出）',
  low: '低强度（轻量快速）',
  medium: '标准强度（推荐均衡）',
  high: '深度思考（复杂排障推理）',
};
const memoryCategories = {preference: '个人偏好', device: '设备别名', network: '网络拓扑', rule: '运维规则', note: '重要备注'};
const pairNotes = {
  starting: '正在获取微信二维码…',
  waiting: '请使用手机微信扫一扫连接。',
  scanned: '已扫码，请在手机微信上点击确认连接。',
  pin: '请输入手机微信显示的数字验证码。',
  expired: '二维码已过期，请点击重新获取。',
  failed: '暂时无法获取微信二维码，请检查路由器网络后重试。',
  already_bound: '微信提示该 ClawBot 已存在绑定，请在微信插件页管理原有绑定后重新扫码。',
};
const healthLabels = {online: '在线', reconnecting: '正在重连', session_lost: '授权失效，请重新扫码', reply_failed: '有消息等待补发'};

function disclosure(label, body, value = null) {
  return el('details', {class: 'agent-disclosure'},
    el('summary', {}, el('span', {}, label), value),
    el('div', {class: 'agent-disclosure-body'}, body));
}

function deepSeekGuide() {
  const link = el('a', {href: 'https://platform.deepseek.com/api_keys', target: '_blank', rel: 'noopener noreferrer'}, 'DeepSeek API 开放平台');
  return card('DeepSeek 新手引导', el('ol', {class: 'agent-guide'},
    el('li', {}, '点击打开', link, '并完成注册或登录。'),
    el('li', {}, '进入「用量信息 / 充值」确认账户有可用余额，随后打开左侧「API keys」创建并复制密钥。'),
    el('li', {}, '回到本页粘贴 API Key，点击「检测并获取模型」，可从列表选择或手动输入模型 ID，点击保存。'),
    el('li', {}, '打开手机微信「我 → 设置 → 插件」确认开启 ClawBot；点击下方「连接微信」扫码确认后，即可在微信里直接指挥 Sios-AI智能助手。')
  ));
}

function qrImage({path, size}) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 ' + size + ' ' + size);
  svg.setAttribute('role', 'img');
  svg.setAttribute('aria-label', '微信 ClawBot 连接二维码');
  const dots = document.createElementNS(ns, 'path');
  dots.setAttribute('d', path);
  svg.append(dots);
  return svg;
}

function formatRss(kb) {
  if (!Number.isFinite(kb) || kb <= 0) return '';
  return kb >= 1024 ? (kb / 1024).toFixed(1) + ' MB' : kb + ' KB';
}

function scheduleRuleLabel(item) {
  if (item.kind === 'daily') {
    const days = Array.isArray(item.weekdays) && item.weekdays.length
      ? item.weekdays.map(d => ['', '周一', '周二', '周三', '周四', '周五', '周六', '周日'][d] || '').filter(Boolean).join('、') + ' '
      : '每日 ';
    return days + (item.time_hhmm || '--:--');
  }
  if (item.kind === 'interval') {
    const secs = Number(item.interval_seconds) || 0;
    if (secs >= 3600 && secs % 3600 === 0) return '每 ' + (secs / 3600) + ' 小时';
    if (secs >= 60 && secs % 60 === 0) return '每 ' + (secs / 60) + ' 分钟';
    return '每 ' + secs + ' 秒';
  }
  return '单次定时';
}

export function agentPage(initial, {call, confirm, recordRead}) {
  let state = initial, pending = false, chatPending = false, timer, disposed = false;
  let lastPair = '', readSequence = 0;
  const notice = operationNotice();

  // --- 1. AI Provider & Thinking Effort Card ---
  const vendor = select('vendor', providers, state.provider?.vendor || 'deepseek');
  const format = select('format', formats, state.provider?.format || defaultFormats[vendor.value] || 'chat');
  const url = el('input', {
    type: 'url',
    maxlength: 512,
    value: state.provider?.url || urls.deepseek,
    placeholder: 'https://…',
    required: true,
    autocomplete: 'off',
    spellcheck: 'false'
  });
  const key = el('input', {
    type: 'password',
    maxlength: 2048,
    autocomplete: 'new-password',
    'aria-label': 'API Key',
    placeholder: state.provider ? '留空沿用已保存的密钥' : '粘贴供应商提供的 API Key'
  });
  const secret = passwordField(key, '显示或隐藏 API Key');
  const model = el('input', {
    required: true,
    maxlength: 200,
    value: state.provider?.model || '',
    placeholder: '请手动输入模型 ID（也可先检测后选择）',
    autocomplete: 'off',
    spellcheck: 'false'
  });
  const thinkingSelect = select('thinking', thinkingOptions, state.provider?.thinking || 'medium');
  const catalogue = select('models', {'': '选择获取到的模型'}, '');
  const catalogueRow = field('上游模型列表', catalogue);
  catalogueRow.hidden = true;
  catalogue.addEventListener('change', () => { if (catalogue.value) model.value = catalogue.value; });
  const formatRow = field('接入格式', format);
  const modelNote = el('p', {class: 'hint', role: 'status', hidden: true});
  const guide = deepSeekGuide();

  const providerSummary = el('div', {});
  const edit = button('修改接入设置', () => showEditor(true));
  const refreshBtn = button('刷新运行状态', () => refresh(true));
  const cancelEdit = button('取消', () => {
    const saved = state.provider;
    if (!saved) return;
    vendor.value = saved.vendor;
    format.value = saved.format;
    url.value = saved.url;
    model.value = saved.model;
    thinkingSelect.value = saved.thinking || 'medium';
    resetDetection();
    showEditor(false);
  });
  const providerHeader = el('div', {class: 'agent-overview-row'}, providerSummary, edit);

  // --- 2. WeChat ClawBot Card ---
  const scan = el('div', {class: 'agent-qr', hidden: true});
  const wechatBadgeHost = el('span', {});
  const note = el('p', {role: 'status'});
  const wechatStatusRow = el('div', {class: 'agent-wechat-status'}, note, wechatBadgeHost);
  const pin = el('input', {
    inputmode: 'numeric',
    maxlength: 8,
    pattern: '[0-9]{4,8}',
    required: true,
    autocomplete: 'one-time-code',
    placeholder: '输入微信验证码'
  });
  const pinSend = button('提交验证', () => {}, {submit: true, primary: true});
  const pinForm = el('form', {
    class: 'settings-form agent-inline-form',
    hidden: true,
    onsubmit: event => {
      event.preventDefault();
      if (pinForm.reportValidity()) void update('pair_pin', {pin: pin.value});
    }
  }, field('微信验证码', pin), el('div', {class: 'agent-form-actions'}, pinSend));
  const connect = button('连接微信', () => update('pair_start'), {primary: true});
  const cancelPair = button('取消扫码', () => update('pair_cancel'));
  const check = button('检查连接', () => refresh(true));
  const disconnect = button('解除绑定', async () => {
    if (await confirm('解除微信绑定', '解除后，当前微信 ClawBot 会停止接收和回复消息（已保存的独立记忆与定时任务不受影响）。', '解除绑定', true, screen)) {
      await update('disconnect');
    }
  }, {danger: true});
  const bindingActions = disclosure('连接管理', el('div', {class: 'agent-management-actions'}, check, disconnect));
  const wechat = card('微信 ClawBot',
    el('div', {class: 'agent-overview-row'}, wechatStatusRow,
      el('div', {class: 'agent-management-actions'}, cancelPair, connect)),
    scan, pinForm, bindingActions
  );

  // --- 3. Online Chat & Diagnostics Test Card ---
  const chatInput = el('textarea', {
    class: 'agent-textarea',
    rows: 3,
    maxlength: 2000,
    placeholder: '输入指令直接测试智能助手，例如：只读排查一下最近网络和 5G 信号状态、查最新收件箱短信、10 分钟后提醒我喝水…'
  });
  const chatReplyBox = el('div', {class: 'agent-chat-reply', hidden: true});
  const chatClearBtn = button('清空', () => {
    chatInput.value = '';
    chatReplyBox.hidden = true;
    chatInput.focus();
  });
  const chatSend = button('发送测试', () => void runChatTest(), {primary: true});
  const quickPrompts = [
    ['查 5G 信号与温度', '帮我查看当前 5G 蜂窝信号强度、CPU/内存占用与设备温度。'],
    ['只读排查网络健康', '请以只读模式帮我检查当前 5G 拨号、DNS、IPv6 与最近系统日志是否有异常，不要修改任何配置。'],
    ['查最新短信', '帮我看看收件箱里最近收到的短信，有验证码也列出来。'],
    ['查面板灯与网口', '查看目前前面板指示灯状态和有线网口工作模式。'],
  ];
  const chipRow = el('div', {class: 'agent-chips'}, ...quickPrompts.map(([label, text]) =>
    el('button', {
      type: 'button',
      class: 'agent-chip',
      onclick: () => { chatInput.value = text; chatInput.focus(); }
    }, label)
  ));
  const chatCard = card('在线对话与诊断测试',
    hint('无需打开手机微信，也可在此直接与 Sios-AI智能助手对话，按当前设定的思考强度测试只读故障排查、系统控制、记忆与定时任务。'),
    el('div', {class: 'agent-chat-box'},
      chipRow,
      chatInput,
      el('div', {class: 'agent-form-actions'}, chatClearBtn, chatSend),
      chatReplyBox
    )
  );

  // --- 4. Persistent Memory Card ---
  const memoryList = el('div', {class: 'agent-list'});
  const memCategory = select('memory_category', memoryCategories, 'preference');
  const memContent = el('input', {
    maxlength: 1000,
    placeholder: '例如：晚间 23:00 后回复尽量简短；MAC 末尾 3A 的设备是书房台式机',
    autocomplete: 'off'
  });
  const memForm = el('form', {
    class: 'settings-form agent-inline-form',
    hidden: true,
    onsubmit: event => {
      event.preventDefault();
      const val = memContent.value.trim();
      if (!val) { memContent.focus(); return; }
      void update('memory_save', {category: memCategory.value, content: val}, () => {
        memContent.value = '';
        memForm.hidden = true;
        toggleMemAdd.textContent = '添加记忆';
      });
    }
  },
    field('记忆分类', memCategory),
    field('记忆内容', memContent),
    el('div', {class: 'agent-form-actions'},
      button('取消', () => { memForm.hidden = true; toggleMemAdd.textContent = '添加记忆'; }),
      button('保存记忆', () => {}, {submit: true, primary: true})
    )
  );
  const toggleMemAdd = button('添加记忆', () => {
    memForm.hidden = !memForm.hidden;
    toggleMemAdd.textContent = memForm.hidden ? '添加记忆' : '收起表单';
    if (!memForm.hidden) memContent.focus();
  });
  const clearMemBtn = button('清空记忆', async () => {
    if (await confirm('清空持久记忆库', '清空后，所有已保存的偏好、设备备注与运维规则将被移除，不可恢复。', '清空全部', true, screen)) {
      await update('memory_clear');
    }
  }, {danger: true});
  const memoryCard = card('独立持久记忆库',
    hint('独立保存在 /etc/sios-ai/memory.json，清空微信上下文或重启路由器均不会丢失；智能助手每次对话都会自动读取并参考以下记忆。'),
    memoryList,
    memForm,
    el('div', {class: 'agent-toolbar-actions'}, clearMemBtn, toggleMemAdd)
  );

  // --- 5. Scheduled Reminders & Automated Agent Tasks Card ---
  const scheduleList = el('div', {class: 'agent-list'});
  const schedMode = select('sched_mode', {
    notify: '消息提醒（直接推送至微信与通知中心）',
    agent_task: '智能助手执行（到点以完整权限操控路由器并汇报）'
  }, 'notify');
  const schedKind = select('sched_kind', {
    daily: '每日定时（HH:MM）',
    once: '单次延时（分钟后）',
    interval: '周期循环（每隔 N 分钟）'
  }, 'daily');
  const schedTime = el('input', {type: 'time', value: '08:30'});
  const schedMinutes = el('input', {type: 'number', min: 1, max: 43200, value: '10', inputmode: 'numeric'});
  const schedTimeRow = field('每日执行时刻', schedTime);
  const schedMinutesRow = field('间隔分钟数', schedMinutes);
  schedMinutesRow.hidden = true;
  schedKind.addEventListener('change', () => {
    const isDaily = schedKind.value === 'daily';
    schedTimeRow.hidden = !isDaily;
    schedMinutesRow.hidden = isDaily;
    const lbl = schedMinutesRow.querySelector('span');
    if (lbl) lbl.textContent = schedKind.value === 'once' ? '延时分钟数' : '循环间隔（分钟）';
  });
  const schedTitle = el('input', {maxlength: 80, placeholder: '例如：早间 5G 状态日报 / 晚间自动关面板灯', autocomplete: 'off'});
  const schedContent = el('textarea', {
    class: 'agent-textarea',
    rows: 2,
    maxlength: 1200,
    placeholder: '消息提醒填写提醒文字；智能助手执行填写要自动执行的指令（例如：关闭路由器全部前面板灯并检查是否有新短信）。'
  });
  const schedForm = el('form', {
    class: 'settings-form agent-inline-form',
    hidden: true,
    onsubmit: event => {
      event.preventDefault();
      const contentVal = schedContent.value.trim();
      if (!contentVal) { schedContent.focus(); return; }
      const spec = {
        title: schedTitle.value.trim(),
        mode: schedMode.value,
        kind: schedKind.value,
        content: contentVal,
      };
      if (schedKind.value === 'daily') {
        spec.time_hhmm = schedTime.value || '08:30';
      } else {
        const mins = Math.max(1, Number.parseInt(schedMinutes.value, 10) || 10);
        if (schedKind.value === 'once') spec.delay_seconds = mins * 60;
        else spec.interval_seconds = mins * 60;
      }
      void update('schedule_create', {payload: JSON.stringify(spec)}, () => {
        schedTitle.value = '';
        schedContent.value = '';
        schedForm.hidden = true;
        toggleSchedAdd.textContent = '新建定时';
      });
    }
  },
    field('任务模式', schedMode),
    field('触发规则', schedKind),
    schedTimeRow,
    schedMinutesRow,
    field('任务标题（可选）', schedTitle),
    field('提醒内容或执行指令', schedContent),
    el('div', {class: 'agent-form-actions'},
      button('取消', () => { schedForm.hidden = true; toggleSchedAdd.textContent = '新建定时'; }),
      button('创建定时任务', () => {}, {submit: true, primary: true})
    )
  );
  const toggleSchedAdd = button('新建定时', () => {
    schedForm.hidden = !schedForm.hidden;
    toggleSchedAdd.textContent = schedForm.hidden ? '新建定时' : '收起表单';
    if (!schedForm.hidden) schedContent.focus();
  });
  const scheduleCard = card('定时提醒与自动化任务',
    hint('不仅可以在此手动管理，也可以直接在微信中对智能助手说“今晚 11 点帮我关掉面板灯”或“每天早上 8 点查一下 5G 信号发给我”自动创建。'),
    scheduleList,
    schedForm,
    el('div', {class: 'agent-toolbar-actions'}, toggleSchedAdd)
  );

  function resetDetection(clearKey = true) {
    if (clearKey) { key.value = ''; secret.hide(); }
    catalogueRow.hidden = true;
    modelNote.hidden = true;
  }

  vendor.addEventListener('change', () => {
    url.value = urls[vendor.value];
    format.value = defaultFormats[vendor.value] || 'chat';
    model.value = '';
    resetDetection();
    syncEditor();
  });
  url.addEventListener('input', () => { resetDetection(false); syncEditor(); });
  format.addEventListener('change', () => { resetDetection(false); syncEditor(); });
  key.addEventListener('input', () => resetDetection(false));

  function payload() {
    return {
      vendor: vendor.value,
      format: format.value,
      url: url.value.trim(),
      key: key.value.trim(),
      model: model.value.trim(),
      thinking: thinkingSelect.value || 'medium',
    };
  }

  function syncEditor() {
    formatRow.hidden = vendor.value !== 'custom';
    guide.hidden = vendor.value !== 'deepseek' || form.hidden;
    const saved = state.provider;
    key.required = !saved || saved.vendor !== vendor.value || saved.url !== url.value.trim().replace(/\/+$/, '')
      || (vendor.value === 'custom' && saved.format !== format.value);
  }

  function showEditor(visible) {
    form.hidden = !visible;
    providerHeader.hidden = visible;
    syncEditor();
  }

  const detect = button('检测并获取模型', async () => {
    syncEditor();
    if (!url.reportValidity() || !key.reportValidity()) return;
    await operation('正在检测上游接入并读取模型列表…', async () => {
      const detected = await call('agent_action', {action: 'models', ...payload()});
      catalogue.replaceChildren(el('option', {value: ''}, '选择获取到的模型'),
        ...detected.models.map(id => el('option', {value: id}, id)));
      catalogueRow.hidden = !detected.models.length;
      modelNote.hidden = false;
      modelNote.textContent = detected.models.length
        ? '接入成功，返回 ' + detected.models.length + ' 个模型' + (detected.partial ? '（首页）' : '') + '。可从列表选择，也可手动输入任意模型 ID。'
        : '接入成功，上游未返回模型目录。请直接手动输入模型 ID。';
    });
  });
  const save = button('保存接入设置', () => {}, {submit: true, primary: true});
  const form = el('form', {
    class: 'settings-form agent-editor-form',
    novalidate: true,
    onsubmit: event => {
      event.preventDefault();
      syncEditor();
      if (form.reportValidity()) void update('save', payload());
    }
  },
    field('供应商', vendor),
    formatRow,
    field('基础 URL', url),
    field('API Key', secret),
    field('模型 ID', model),
    catalogueRow,
    disclosure('高级选项', field('思考强度', thinkingSelect)),
    modelNote,
    el('div', {class: 'form-buttons actions agent-form-actions'}, cancelEdit, detect, save)
  );

  const runtimeSummary = el('div', {});
  const memoryCount = el('span', {class: 'agent-section-value'});
  const scheduleCount = el('span', {class: 'agent-section-value'});
  const tools = card('工具与管理',
    disclosure('长期记忆', memoryCard.querySelector('.group'), memoryCount),
    disclosure('定时任务', scheduleCard.querySelector('.group'), scheduleCount),
    disclosure('对话测试与诊断', el('div', {class: 'agent-diagnostics'},
      runtimeSummary, el('div', {class: 'agent-management-actions'}, refreshBtn), chatCard.querySelector('.group')))
  );
  const screen = settingsPage(card('模型接入', providerHeader, form), guide, wechat, tools);
  screen.classList.add('agent-page');
  screen.dispose = () => { disposed = true; clearTimeout(timer); notice.clear(); };
  screen.refreshCurrent = () => refresh(true);

  async function runChatTest() {
    if (chatPending || pending || disposed) return;
    const prompt = chatInput.value.trim();
    if (!prompt) { chatInput.focus(); return; }
    chatPending = true;
    chatSend.disabled = true;
    chatClearBtn.disabled = true;
    chatInput.disabled = true;
    const activeThinking = state.provider?.thinking || 'medium';
    const thinkingBadgeLabel = thinkingOptions[activeThinking] || '标准强度';
    chatReplyBox.hidden = false;
    chatReplyBox.dataset.state = 'loading';
    chatReplyBox.replaceChildren(
      el('div', {class: 'agent-chat-meta'},
        el('span', {}, 'Sios-AI智能助手正在思考并调用系统工具…'),
        badge(thinkingBadgeLabel, 'neutral')
      )
    );
    try {
      const started = await call('agent_action', {action: 'chat_start', prompt});
      const jobId = started?.job || '';
      let res = null;
      const deadline = Date.now() + 165000;
      while (Date.now() < deadline && !disposed) {
        await new Promise(r => setTimeout(r, 1200));
        if (disposed) return;
        const polled = await call('agent_action', {action: 'chat_poll', id: jobId});
        if (polled?.status === 'done') { res = polled; break; }
        if (polled?.status === 'error') { throw new Error(polled.error || '测试请求执行失败'); }
      }
      if (!res) throw new Error('等待智能助手回复超时，可尝试调低思考强度后重试。');
      const current = await call('agent_status');
      if (disposed) return;
      state = current;
      recordRead?.();
      chatReplyBox.dataset.state = 'done';
      chatReplyBox.replaceChildren(
        el('div', {class: 'agent-chat-meta'},
          el('span', {}, 'Sios-AI智能助手回复'),
          badge(thinkingBadgeLabel, 'good')
        ),
        el('div', {class: 'agent-chat-text'}, res?.reply || '（无文本返回）')
      );
      render();
    } catch (error) {
      if (disposed) return;
      chatReplyBox.dataset.state = 'error';
      chatReplyBox.replaceChildren(
        el('div', {class: 'agent-chat-meta'}, '测试请求未完成'),
        el('div', {class: 'agent-chat-text'}, error.message || '请求失败')
      );
    } finally {
      chatPending = false;
      if (!disposed) {
        chatSend.disabled = false;
        chatClearBtn.disabled = false;
        chatInput.disabled = false;
      }
    }
  }

  function renderMemories() {
    const items = Array.isArray(state.memories) ? state.memories : [];
    clearMemBtn.hidden = !items.length;
    if (!items.length) {
      memoryList.replaceChildren(el('p', {class: 'agent-empty'}, '暂无已保存的独立记忆。你可在微信对话中直接让智能助手记住任何偏好或备注，也可点击下方「添加记忆」手动录入。'));
      return;
    }
    memoryList.replaceChildren(...items.map(item => {
      const catLabel = memoryCategories[item.category] || '备注';
      const delBtn = button('删除', async () => {
        if (await confirm('删除此条记忆', '删除后智能助手在后续对话中将不再参考这条记录。', '删除', true, screen)) {
          await update('memory_delete', {id: item.id});
        }
      }, {danger: true});
      return el('div', {class: 'agent-item'},
        el('div', {class: 'agent-item-main'},
          el('div', {class: 'agent-item-head'},
            badge(catLabel, 'neutral'),
            el('small', {class: 'agent-item-time'}, item.updated_local || '')
          ),
          el('p', {class: 'agent-item-body'}, item.content || '')
        ),
        el('div', {class: 'agent-item-side'}, delBtn)
      );
    }));
  }

  function renderSchedules() {
    const items = Array.isArray(state.schedules) ? state.schedules : [];
    if (!items.length) {
      scheduleList.replaceChildren(el('p', {class: 'agent-empty'}, '暂无定时提醒或自动化任务。支持单次提醒、每日定时与周期巡检任务。'));
      return;
    }
    scheduleList.replaceChildren(...items.map(item => {
      const isAgentTask = item.mode === 'agent_task';
      const toggleBtn = button(item.enabled ? '暂停' : '启用', () =>
        update('schedule_toggle', {id: item.id, enabled: item.enabled ? 'false' : 'true'}));
      const delBtn = button('删除', async () => {
        if (await confirm('删除定时任务', '确认删除「' + (item.title || '未命名任务') + '」吗？', '删除', true, screen)) {
          await update('schedule_delete', {id: item.id});
        }
      }, {danger: true});
      const metaParts = [scheduleRuleLabel(item)];
      if (item.enabled && item.next_run_local) metaParts.push('下次：' + item.next_run_local);
      else if (!item.enabled) metaParts.push('已暂停/已完成');
      return el('div', {class: 'agent-item', 'data-disabled': String(!item.enabled)},
        el('div', {class: 'agent-item-main'},
          el('div', {class: 'agent-item-head'},
            el('strong', {class: 'agent-item-title'}, item.title || '定时任务'),
            badge(isAgentTask ? '智能助手执行' : '消息提醒', isAgentTask ? 'good' : 'neutral'),
            !item.enabled ? badge('已停用', 'warn') : null
          ),
          el('p', {class: 'agent-item-body'}, item.content || ''),
          el('small', {class: 'agent-item-time'}, metaParts.join(' · ')),
          item.last_result ? el('small', {class: 'agent-item-result'}, '上次执行：' + item.last_result) : null
        ),
        el('div', {class: 'agent-item-side'}, toggleBtn, delBtn)
      );
    }));
  }

  function render() {
    const saved = state.provider;
    if (saved) {
      const provider = providers[saved.vendor] || saved.vendor;
      providerSummary.replaceChildren(
        el('strong', {}, saved.model),
        el('small', {class: 'muted'}, provider)
      );
      if (form.hidden) thinkingSelect.value = saved.thinking || 'medium';
      const runtime = state.runtime || {};
      runtimeSummary.replaceChildren(statusList([
        ['服务状态', runtime.running ? '运行中' : '待启动'],
        ['内存占用', formatRss(runtime.rss_kb) || '—'],
        ['接入协议', formats[saved.format] || saved.format],
      ]));
      memoryCount.textContent = String(state.memories?.length || 0) + ' 条';
      scheduleCount.textContent = String(state.schedules?.length || 0) + ' 项';
    }
    cancelEdit.hidden = !saved;
    wechat.hidden = !saved;
    tools.hidden = !saved;

    const pair = state.pair;
    const active = ['starting', 'waiting', 'scanned', 'pin'].includes(pair?.status);
    const signature = JSON.stringify(pair);
    if (lastPair !== signature) {
      lastPair = signature;
      scan.replaceChildren(...(pair?.qr ? [qrImage(pair.qr)] : []));
      scan.hidden = !pair?.qr;
    }

    if (state.wechat && !active) {
      const h = state.health || 'online';
      const tone = h === 'online' ? 'good' : (h === 'reconnecting' ? 'neutral' : 'warn');
      wechatBadgeHost.replaceChildren(badge(healthLabels[h] || '已绑定', tone));
    } else if (active) {
      wechatBadgeHost.replaceChildren(badge('正在绑定', 'neutral'));
    } else {
      wechatBadgeHost.replaceChildren(badge('未绑定', 'neutral'));
    }

    const message = pairNotes[pair?.status] || (state.wechat
      ? '在微信 ClawBot 中继续对话。'
      : '用微信扫码绑定后即可对话。');
    if (note.textContent !== message) note.textContent = message;
    pinForm.hidden = pair?.status !== 'pin';
    if (pinForm.hidden) pin.value = '';
    connect.hidden = active;
    connect.textContent = state.wechat ? '重新绑定' : pair ? '重新获取二维码' : '连接微信';
    cancelPair.hidden = !active;
    bindingActions.hidden = !state.wechat || active;


    if (saved) {
      renderMemories();
      renderSchedules();
    }

    clearTimeout(timer);
    if (active && !pending) timer = setTimeout(() => refresh(false), 2000);
  }

  async function refresh(manual) {
    if (disposed || pending) return;
    const request = ++readSequence;
    try {
      const current = await call('agent_status');
      if (!disposed && !pending && request === readSequence) {
        state = current;
        recordRead?.();
        render();
      }
    } catch (error) {
      if (disposed) return;
      if (manual) notice.show('error', error.message);
      else if (error.code !== 'session') timer = setTimeout(() => refresh(false), 5000);
    }
  }

  async function operation(message, run) {
    if (pending || disposed) return;
    pending = true;
    ++readSequence;
    clearTimeout(timer);
    const controls = [...screen.querySelectorAll('button,input,select,textarea')];
    controls.forEach(control => { control.disabled = true; });
    notice.show('pending', message);
    try {
      await run();
      if (!disposed) notice.show('success', '设置已更新');
    } catch (error) {
      if (!disposed) notice.show('error', error.message);
    } finally {
      pending = false;
      if (!disposed) {
        controls.forEach(control => { control.disabled = false; });
        render();
      }
    }
  }

  function update(action, args = {}, onDone) {
    const msg = '正在处理您的设置，请稍候…';
    return operation(msg, async () => {
      await call('agent_action', {action, ...args});
      state = await call('agent_status');
      if (disposed) return;
      recordRead?.();
      if (action === 'pair_pin') pin.value = '';
      if (action === 'save') {
        resetDetection();
        key.placeholder = '留空沿用已保存的密钥';
        showEditor(false);
      }
      onDone?.();
    });
  }

  recordRead?.();
  showEditor(!state.provider);
  render();
  return screen;
}
