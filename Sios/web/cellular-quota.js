import {operationNotice} from './operation-notice.js';
import {el, button, card, field, formSection, select, settingsPage, statusList} from './ui.js';
import {bytes} from './display.js';
import {usageTotals} from './traffic.js';
import {feature} from './features.js';

const labels = {monitoring:'计量中', waiting:'等候用量读数', pausing:'正在断开蜂窝连接', paused:'蜂窝连接已断开',
  netifd_error:'无法确认连接状态', config_error:'无法读取限额设置'};
const reasons = {daily:'已达日限额', monthly:'已达月限额', both:'已达日限额和月限额'};
const scale = {MB:2 ** 20, GB:2 ** 30};
const maximum = 100000000 * scale.MB;

function limitField(period, title) {
  const input = el('input',{type:'number', min:0, step:'any', inputmode:'decimal', placeholder:'不限额'});
  const unit = select(`${period}_unit`,{MB:'MB',GB:'GB'},'MB');
  unit.dataset.presentation='segments';
  unit.setAttribute('aria-label',title+'单位');
  const range = () => {input.max=maximum / scale[unit.value]; input.setCustomValidity('');};
  unit.addEventListener('change',range);
  input.addEventListener('input',()=>input.setCustomValidity(''));
  range();
  return {
    row:el('div',{class:'quota-field'},field(title,input),unit),
    read() {
      const value=Math.round(Number(input.value)*scale[unit.value]);
      if(input.valueAsNumber>0 && value===0) input.setCustomValidity('限额至少为 1 字节。');
      return {[period+'_bytes']:String(value), [period+'_unit']:unit.value};
    },
    fill(limits) {
      unit.value=limits?.[period+'_unit'] || 'MB'; range();
      const value=limits?.[period+'_bytes'];
      input.value=value ? String(value/scale[unit.value]) : '';
    },
  };
}

export function quotaPage(initial, {call, apply, outlet, confirm}) {
  const settingsNotice=operationNotice();
  const daily=limitField('daily','日限额'), monthly=limitField('monthly','月限额');
  const days = Object.fromEntries(Array.from({length:31}, (_,index) => [index+1, `${index+1} 日`]));
  const resetDay = select('reset_day',days,'1');
  const resetTime = el('input',{type:'time',name:'reset_time',step:60,required:true});
  function fillSchedule(schedule) {
    const {day = 1, minute = 1} = schedule || {};
    const pad = value => String(value).padStart(2,'0');
    resetDay.value = String(day);
    resetTime.value = `${pad(Math.floor(minute/60))}:${pad(minute%60)}`;
  }
  const message=outlet(), save=button('保存设置',null,{primary:true,submit:true});
  let usage;
  const readouts=[el('span'),el('span'),el('span'),el('span')];
  function paint(next) {
    usage=usageTotals(next?.usage);
    readouts[0].textContent=bytes(usage.today);
    readouts[1].textContent=bytes(usage.month);
    readouts[3].textContent=next?.usage?.nextMonthlyReset || '等待设备计量';
    readouts[2].textContent=[labels[next?.state] || labels.waiting, reasons[next?.reason]].filter(Boolean).join(' · ');
  }
  const form=el('form',{class:'settings-form'},formSection('套餐限额','1 GB = 1024 MB。留空或填 0 表示不限额。',daily.row,monthly.row),
    formSection('月流量清零','按北京时间。所选日期超过当月天数时，在当月最后一天清零。',
      el('div',{class:'quota-reset-fields'},field('每月清零日',resetDay),field('清零时间',resetTime)),
      el('p',{class:'hint'},'修改时间后，在下一个符合设置的日期和时间清零。')),
    el('p',{class:'hint'},'日用量在设备当地时间 00:00 清零。任一限额用完即断开蜂窝网络，两个周期均有余量时可恢复连接。'),
    el('div',{class:'form-buttons'},save),message);
  form.addEventListener('submit',event=>{
    event.preventDefault();
    if (!form.reportValidity()) return;
    const [hour,minute] = resetTime.value.split(':').map(Number);
    const values = {...daily.read(),...monthly.read(),reset_day:resetDay.value,reset_minute:String(hour*60+minute)};
    if (!form.reportValidity()) return;
    void apply(save,message,async()=>{
      const reached=(cap,used)=>Number(cap)>0 && used!=null && used>=Number(cap);
      if ((reached(values.daily_bytes,usage.today) || reached(values.monthly_bytes,usage.month)) &&
          !await confirm('断开蜂窝连接？','当前用量已达到填写的限额。保存后会断开蜂窝网络，仍可通过局域网管理设备。','保存并断开',true,form)) {
        message.textContent='';return;
      }
      settingsNotice.pending();
      try {
        const result=await call('cellular_quota_save',values);
        daily.fill(result.limits); monthly.fill(result.limits); fillSchedule(result.limits?.monthly_reset);
        paint(result);
        settingsNotice.success();
      } catch(error) {
        settingsNotice.show('error','设置失败',{detail:error.message});
      }
    });
  });
  const screen=settingsPage(card('已用流量',el('p',{class:'hint'},feature('swrt')?'按 QModem 蜂窝网卡的上下行合计，换卡后继续累计。':'与首页同步，按默认上网接口的上下行合计。'),
    statusList([['今日已用流量',readouts[0]],['本月已用流量',readouts[1]],['当前状态',readouts[2]],['下次月结（北京时间）',readouts[3]]])),card(null,form));
  daily.fill(initial?.limits); monthly.fill(initial?.limits); fillSchedule(initial?.limits?.monthly_reset); paint(initial);
  screen.updateCellular=fresh=>paint(fresh?.quota);
  return screen;
}
