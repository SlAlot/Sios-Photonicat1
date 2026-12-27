import {uploadModem} from './api.js';
import {operationNotice} from './operation-notice.js';
import {bytes} from './display.js';
import {el, button, card, field, hint, select, settingsPage} from './ui.js';

function imagePicker(title) {
  const input = el('input',{type:'file',accept:'.img,.bin',hidden:true,'aria-label':title});
  const detail = el('small',{dir:'auto','aria-live':'polite'});
  const choose = button('选择文件',()=>input.click());
  choose.setAttribute('aria-label','选择'+title);
  const content = el('div',{class:'modem-file'},
    el('div',{class:'modem-file-copy'},el('strong',{},title),detail),choose,input);
  function paint(staged) {
    const file = input.files[0] || staged;
    detail.textContent = file ? file.name+' · '+bytes(file.size) : staged === null ? '已校验' : '支持 .img、.bin';
    detail.title = file?.name || '';
    choose.textContent = input.files.length || staged !== undefined ? '重新选择' : '选择文件';
  }
  return {input, choose, content, paint};
}

export function modemPage({call, confirm}) {
  const modem = imagePicker('Modem 镜像');
  const dsp = imagePicker('DSP 镜像');
  const pickers = [modem,dsp];
  const slots = select('modem-flash-slots',{both:'A/B 双槽',current:'仅当前槽'},'both');
  const feedback = operationNotice();
  const current = el('strong',{},'—');
  const result = el('p',{class:'modem-flash-result',role:'status'});
  let job;
  let pending = false;
  let timer;
  let uploaded;

  const upload = button('上传并校验', async () => {
    const files = pickers.map(picker=>picker.input.files[0]);
    if (files.some(file=>!file)) return;
    const refocus = document.activeElement === upload;
    await operate('正在上传并校验两份镜像…', async () => {
      job = await uploadModem(...files);
      uploaded = {id:job.stage,files:files.map(({name,size})=>({name,size}))};
      clearSelection();
    });
    if (refocus && !install.hidden && !install.disabled) install.focus();
  }, {primary:true});
  const install = button('刷入镜像', async () => {
    const stage = job?.stage;
    const target = slots.value;
    if (!stage || install.disabled) return;
    const label = target === 'both' ? 'A/B 双槽' : job.slot.toUpperCase()+' 槽';
    if (await confirm('刷入 Modem', '将把两份镜像写入'+label+'。刷入期间请保持供电，校验完成后重启设备。', '确认刷入', true, page)) {
      await operate('正在提交刷入任务…', async () => {
        job = await call('modem_flash_action',{action:'install',slots:target,stage});
      });
    }
  }, {primary:true});
  const recover = button('恢复原镜像', async () => {
    if (await confirm('恢复原镜像','设备将用刷入前的备份恢复相关分区。请保持设备供电。','确认恢复',true,page)) {
      await operate('正在提交恢复任务…', async () => {
        job = await call('modem_flash_action',{action:'restore'});
      });
    }
  }, {primary:true});
  const refresh = button('刷新状态',()=>read(),{icon:'refresh-cw'});
  const reset = button('清除选择',()=>{clearSelection();controls();});
  const images = el('section',{class:'modem-flash-images','aria-labelledby':'modem-images-title'},
    el('h2',{id:'modem-images-title'},'镜像文件'),
    hint('请选择同一基带版本的 Modem 和 DSP。'),
    el('div',{class:'modem-file-list'},pickers.map(picker=>picker.content)));
  const destination = el('section',{class:'modem-flash-destination','aria-labelledby':'modem-slot-title'},
    el('h2',{id:'modem-slot-title'},'槽位'),
    el('div',{class:'modem-current-slot'},el('span',{},'当前启动槽'),current),
    field('刷入目标',slots));
  const page = settingsPage(card(null,el('div',{class:'modem-flash-panel'},
    el('div',{class:'modem-flash-body'},images,destination),
    el('div',{class:'modem-flash-footer'},result,el('div',{class:'actions'},refresh,reset,upload,install,recover)))));
  page.classList.add('modem-flash-page');

  function clearSelection() {
    for (const picker of pickers) picker.input.value = '';
  }

  function controls() {
    const stage = job?.stage;
    const busy = pending || Boolean(job?.busy);
    const special = ['restart','recovery'].includes(job?.phase);
    const locked = busy || !job?.writable || special;
    const count = pickers.filter(picker=>picker.input.files.length).length;
    const ready = stage && count === 0;
    for (const [index,picker] of pickers.entries()) {
      picker.choose.disabled = locked;
      picker.paint(stage ? (uploaded?.id === stage ? uploaded.files[index] : null) : undefined);
    }
    slots.disabled = locked;
    slots.options[0].disabled = !job?.both;
    if (job && !job.both) slots.value = 'current';
    current.textContent = job?.slot ? job.slot.toUpperCase()+' 槽' : '—';

    upload.hidden = Boolean(ready) || special;
    upload.disabled = locked || count !== pickers.length;
    install.hidden = !ready || special;
    install.disabled = locked;
    install.textContent = job?.busy && !special ? '刷入中…' : '刷入镜像';
    reset.hidden = count === 0 || special;
    reset.disabled = busy;
    recover.hidden = job?.phase !== 'recovery';
    recover.disabled = busy;
    refresh.disabled = busy;

    result.dataset.phase = job?.phase || '';
    result.textContent = job?.busy ? (job.message || '正在处理刷入任务…')
      : ['restart','recovery','failed','done'].includes(job?.phase) && job.message ? job.message
      : ready ? '两份镜像已校验' : !job ? '正在读取槽位状态…'
      : !job.writable ? '暂时无法确认可写槽位' : count === 2 ? '可上传两份镜像进行校验' : '请选择两份镜像';
  }

  function paint(failure) {
    if (!page.isConnected) {
      feedback.clear();
      return;
    }
    controls();
    clearTimeout(timer);
    if (failure) feedback.show('error',failure);
    else if (job?.busy) feedback.show('pending',job.message || '正在校验设备状态…');
    else if (job?.message) {
      const tone = {failed:'error',recovery:'warning',restart:'success',done:'success'};
      feedback.show(tone[job.phase] || 'warning',job.message);
    } else if (job?.stage) feedback.show('success','两份镜像校验通过，可以刷入。');
    else feedback.clear();
    if (job?.busy) timer = setTimeout(() => {
      if (page.isConnected) void read();
      else feedback.clear();
    },1500);
  }

  async function operate(message, operation) {
    if (pending) return;
    clearTimeout(timer);
    pending = true;
    controls();
    if (message) feedback.show('pending',message);
    let failure;
    try {
      await operation();
    } catch (error) {
      failure = error.message;
    } finally {
      pending = false;
      paint(failure);
    }
  }

  function read() {
    return operate('',async () => { job = await call('modem_flash_status'); });
  }

  for (const picker of pickers) picker.input.addEventListener('change',controls);
  controls();
  queueMicrotask(() => { if (page.isConnected) void read(); });
  return page;
}
