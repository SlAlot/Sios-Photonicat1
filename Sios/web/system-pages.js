import {batteryRow,powerPath} from './battery.js';
import {feature,supports,visible} from './features.js';
import {agentPage} from './agent.js';
import {rollingReading} from './readings.js';
import {el,icon,brandLogo,button,card,field,hint,select,settingRow,settingsPage,statusList} from './ui.js';
import {integratedProfile,bytes,temperatureReading,uptime} from './display.js';
import {uploadFirmware} from './api.js';
import {operationNotice} from './operation-notice.js';
import {systemLogPage} from './system-log.js';

const cityNames={'Asia/Shanghai':'北京、上海','Asia/Hong_Kong':'香港','Asia/Taipei':'台北','Asia/Tokyo':'东京','Europe/London':'伦敦','America/New_York':'纽约'};
const zoneRegions=new Map(Object.entries({Africa:'非洲',America:'美洲',Antarctica:'南极洲',Arctic:'北极',Asia:'亚洲',Atlantic:'大西洋',Australia:'澳大利亚',Europe:'欧洲',Indian:'印度洋',Pacific:'太平洋'}));
function zoneControl(zones,current){
  const control=el('select',{name:'zone'}),groups=new Map();
  for(const zone of zones){
    const region=zoneRegions.get(zone.split('/')[0])||'其他时区';
    if(!groups.has(region)){const group=el('optgroup',{label:region});groups.set(region,group);control.append(group);}
    groups.get(region).append(el('option',{value:zone},Object.hasOwn(cityNames,zone)?cityNames[zone]+' · '+zone:zone));
  }
  control.value=current;return control;
}
function timePage(data,form) {
  if (!data.allowed) return settingsPage(card('设备时钟',hint('此账号没有读取系统时间设置的权限。')));
  const zones=data.zones || [];
  const editor=data.reason || !zones.includes(data.name) ? hint(data.reason || '设备时区目录暂不可用。') :
    form('timezone',data,[field('选择时区',zoneControl(zones,data.name)),hint(integratedProfile()?'每日用量在北京时间 00:01 换日，月度用量按蜂窝流量设置中的重置时间计算。':'今日和本月用量按所选时区的午夜计算。')]);
  const stamp=/^(\d{4}-\d{2}-\d{2}) (\d{2}:\d{2}:\d{2}) ([+-]\d{2})(\d{2})$/.exec(data.observed || '');
  const clock=el('div',{class:'router-clock'},el('strong',{},stamp?.[2] || '—'),
    el('small',{},stamp ? stamp[1]+' · UTC'+stamp[3]+':'+stamp[4] : '暂未读到设备时间'));
  return settingsPage(card('上次读取的设备时间',clock,statusList([
    ['设备时区',data.name || '未设置'],['运行时区',data.matched?'与配置一致':'尚未核实'],['网络校时（NTP）','同步状态未核实']
  ])),card('时区设置',editor));
}

export function systemPages({form,call,apply,outlet,confirm,errorPage,fail,showFreshness,recordOtaRead,getSnapshot,isBusy,build,luci,themes,root,setTheme}) {
const recoveryKey='sios-firmware-recovery';
const recoveryWindow=5*60*1000;
function loadRecovery(){
  try {
    const record=JSON.parse(sessionStorage.getItem(recoveryKey));
    if(record && typeof record.before==='string' && typeof record.target==='string' && Number.isSafeInteger(record.started) && record.started>0)return record;
  } catch { /* No usable recovery record in this tab. */ }
  return null;
}
let updateRecovery=loadRecovery();
function rememberInstall(status,keep=false){
  const record={before:status.current||'',target:status.release?.version||'',bootId:status.bootId||'',keep,started:Date.now()};
  sessionStorage.setItem(recoveryKey,JSON.stringify(record));
  updateRecovery=record;
}
function finishRecovery(){
  sessionStorage.removeItem(recoveryKey);
  updateRecovery=null;
}
let installPolicy=null; // Explicit choice for this image in this signed-in tab only.
const otaLabels = {idle:'待检查',checking:'正在检查',available:'发现新版本',current:'已是最新版本',
  downloading:'正在下载',verifying:'正在校验',ready:'准备就绪',preparing:'正在准备',installing:'正在安装',failed:'更新失败'};

function communityLinks() {
  const codes=[
    ['QQ 进群','sios-group.jpg','使用 QQ 扫码加入 Sios 交流群'],
    ['微信赞赏','sios-wechat.jpg','使用微信扫一扫，赞赏 Sios 作者'],
    ['支付宝赞赏','sios-alipay.png','使用支付宝扫一扫，赞赏 Sios 作者']
  ];
  function show(index) {
    const dialog=el('dialog',{class:'sios-codes','aria-label':'Sios 作者赞赏与进群'});
    const image=el('img',{width:990,height:1153});
    const tabs=codes.map(([label],i)=>el('button',{type:'button',onclick:()=>selectCode(i)},label));
    function selectCode(i){
      const [,file,alt]=codes[i];
      image.alt=alt;
      image.src='./'+file;
      tabs.forEach((tab,j)=>tab.setAttribute('aria-pressed',String(i===j)));
    }
    selectCode(index);
    dialog.append(el('div',{class:'dialog-frame'},
      el('header',{class:'dialog-header'},el('h2',{},'Sios · SlAlot'),
        el('button',{type:'button',onclick:()=>dialog.close()},'关闭')),
      el('div',{class:'dialog-body'},
        el('div',{class:'code-options',role:'group','aria-label':'选择二维码'},tabs),image)));
    const close=()=>dialog.close();
    dialog.addEventListener('close',()=>{
      window.removeEventListener('hashchange',close);
      dialog.remove();
    },{once:true});
    window.addEventListener('hashchange',close);
    document.body.append(dialog);
    dialog.showModal();
  }
  return el('div',{class:'community-links'},
    el('button',{type:'button','aria-haspopup':'dialog',onclick:()=>show(1)},'Sios 作者赞赏码'),
    el('button',{type:'button','aria-haspopup':'dialog',onclick:()=>show(0)},'进群二维码'));
}

function deviceIdentity(data) {
  const raw = {missing:'未找到 raw1 分区',empty:'raw1 分区为空',
    unreadable:'无法读取 raw1 分区',no_identity:'raw1 分区无有效的设备标识'};
  const cardNode = card('设备标识',statusList([
    ['IMEI',data?.imei || '未获取到'],['SN',data?.serial || '未获取到'],
    ['LAN 1 MAC',data?.lan_mac || '未获取到'],['LAN 2 / WAN MAC',data?.wan_mac || '未获取到']
  ]),raw[data?.raw1] ? hint(raw[data.raw1]) : null);
  cardNode.classList.add('about-device-identity');
  return cardNode;
}

function system(data,details,route) {
  const percent = value => Number.isFinite(value) && !data?.system?.stale ? Math.round(value)+'%' : '—';
  if (route.id === 'system/about') return settingsPage(
    card('设备信息',statusList([['型号',data?.board?.model || '—'],['主机名',data?.board?.hostname || '—'],
      ['系统',data?.firmware_version || data?.board?.release?.description || '—'],['内核',data?.board?.kernel || '—'],
      ['Sios 版本',data?.version || '—'],['Sios 构建版本',build()],
      ['Sios-QQ交流群','1065992044'],['作者','SlAlot'],['作者邮箱',el('a',{href:'mailto:737646318@qq.com',class:'about-email'},'737646318@qq.com')]]),communityLinks()),
    !feature('swrt') && supports('device_identity') ? deviceIdentity(details?.data) : null,
    card('运行状态',statusList([
      ['处理器',rollingReading(el,percent(data?.system?.cpu))],['内存',rollingReading(el,percent(data?.system?.memory?.usedPercent))],
      ['温度',rollingReading(el,temperatureReading(data?.system).text)],['运行时间',data?.system?.stale ? '—' : uptime(data?.system?.uptime)]
    ],true),data?.system?.stale || data?.system?.temperature_stale ? hint('部分运行读数已过期，等待重新采集。') : null));
  if (route.id === 'system/update') {
    if (details.error || !details.data) return errorPage('系统更新',details.error || '暂时无法读取固件版本。');
    return otaForm(details.data);
  }
  if (route.id === 'system/time') {
    if (details.error || !details.data) return errorPage('日期与时间',details.error || '暂时无法读取设备时间。');
    return timePage(details.data,form);
  }
  if (route.id === 'system/appearance') return appearancePage();
  if (route.id === 'system/agent') return details?.data
    ? agentPage(details.data,{call,confirm,recordRead:recordOtaRead})
    : errorPage('Sios-AI智能助手',details?.error || '暂时无法读取智能助手设置。');
  if (route.id === 'system/logs') return systemLogPage(()=>call('system_log'));
  if (route.id === 'system/advanced') {
    const tools=settingsPage(card('OpenWrt 管理',
      settingRow('LuCI 管理后台',luci,'external-link','LuCI'),
      settingRow('网络接口',luci+'admin/network/network','globe','LuCI')));
    tools.classList.add('settings-directory','system-tools');return tools;
  }
  const model = data?.board?.model || '路由器';
  const hostname = data?.board?.hostname || '网络面板';
  const identity = el('div', {class:'system-identity', role:'group', 'aria-label':'设备信息'},
    el('strong', {title:model}, model),
    el('span', {title:hostname}, hostname));
  const notifyState = data?.notifications?.enabled === false ? '已关闭' : Number(data?.notifications?.unreadCount) > 0 ? data.notifications.unreadCount + ' 条未读' : '已开启';
  const directory=settingsPage(identity,
    card('通用',settingRow('关于本机','#system/about','router'),
      visible(powerPath())?batteryRow(data.power):null,
      settingRow('通知提醒','#system/notifications','bell',notifyState,'实时小窗、短信验证码、来电与网线状态'),
      settingRow('日期与时间','#system/time','globe','','路由器时钟与时区'),
      visible('system/buttons')?settingRow('设备按键','#system/buttons','settings','','自定义前面板、WPS 与复位键'):null,
      supports('reboot_schedule')?settingRow('定时重启','#system/reboot','reboot-clock','','设置重启时间和重复日期'):null,
      visible('system/lights')?settingRow('设备灯光','#system/lights','panel-light','','管理面板灯开关'):null,
      settingRow('USB 功能','#system/usb','usb-connector','',feature('swrt')?'存储、USB 上联与硬盘保活':'存储、USB 上联与对外供网'),
      settingRow('显示与外观','#system/appearance','sun-moon',themes[root.dataset.theme])),
    card('管理与入门',settingRow('管理账号','#system/account','lock','','修改管理员密码'),settingRow('新手引导','#system/guide','guide-compass','','连接检查、Wi-Fi 与管理账号')),
    card('更新与维护',settingRow('系统更新','#system/update','refresh-cw',details?.data?.currentLabel || details?.data?.current || '','系统固件'),
      settingRow('配置备份','#system/backup','hard-drive','','导出与恢复 Sios 设置')),
    (integratedProfile()||feature('swrt'))?card('软件',
      settingRow('Sios-AI智能助手','#system/agent','ai-agent','','AI 模型接入、思考强度与微信控制'),
      settingRow('软件商店','#system/software','software-bag','','搜索、更新与离线安装软件包'),
      (details?.data?.pluginCount>0||feature('swrt')&&supports('plugins_list'))?settingRow('插件中心','#system/plugins','plugin-puzzle',
        details?.data?.pluginCount?'已装'+details.data.pluginCount+'款插件':'','打开已安装插件的管理页面'):null):null,
    card('诊断与日志',(integratedProfile()||feature('swrt'))?settingRow('调试功能','#system/debug','sliders-horizontal','','无线地区与发射功率'):null,
      settingRow('系统日志','#system/logs','terminal','','最近事件、警告与错误')),
    card('高级管理',
      settingRow('进入 LuCI',luci,'external-link','','在新标签页打开 OpenWrt 管理后台'),
      settingRow('网络接口',luci+'admin/network/network','globe','LuCI')),
    supports('system_reboot')?restartCard():null);
  directory.classList.add('settings-directory','system-directory');return directory;
}

function restartCard() {
  const notice=operationNotice();
  const reboot=el('button',{type:'button',class:'setting-row restart-action','aria-haspopup':'dialog',onclick:restart},
    el('span',{class:'setting-symbol','data-glyph':'power'},icon('power')),
    el('span',{class:'setting-copy'},el('span',{class:'setting-title'},'重启系统'),
      el('small',{},'路由器连接会短暂中断')),
    icon('chevron-right'));
  const section=card('',reboot);
  section.dataset.operation='system-reboot';

  async function restart() {
    const accepted=await confirm('重启系统？','重启期间，连接到路由器的设备会暂时断网。设备恢复后，请重新登录 Sios。',
      '立即重启',true,reboot,{symbol:'power'});
    if(!accepted)return;
    await apply(reboot,null,async()=>{
      notice.show('pending','正在发送重启请求…');
      try{
        const result=await call('system_reboot').catch(error=>{
          if(error.code==='offline')return null;
          throw error;
        });
        if(result&&!result.accepted)throw new Error('设备未接受重启请求。');
        notice.show('pending',result?'系统正在重启…':'正在等待设备重新连接…',{
          detail:'设备恢复后，请重新登录 Sios。'
        });
        const deadline=Date.now()+120000;
        // Let the device shut down before checking the authenticated connection.
        await new Promise(resolve=>setTimeout(resolve,6000));
        while(Date.now()<deadline){
          try{await call('overview');}
          catch(error){if(error.code==='session')return;}
          await new Promise(resolve=>setTimeout(resolve,1200));
        }
        notice.show('warning','暂未确认设备恢复连接。');
      }catch(error){
        notice.show('error',error.message);
      }
    });
  }
  return section;
}

function appearancePage() {
  const choices=el('div',{class:'theme-options',role:'group','aria-label':'颜色模式'},
    Object.entries(themes).map(([value,label])=>el('button',{type:'button',class:'theme-option','data-theme':value,
      'aria-pressed':String(root.dataset.theme===value),onclick:()=>setTheme(value)},
      el('span',{class:'theme-preview','aria-hidden':'true'}),el('span',{},label))));
  const screen=settingsPage(card('颜色模式',choices),card('跟随设备偏好',
    statusList([['动态效果','遵循系统的减少动态效果设置'],['透明效果','遵循系统的减少透明度设置']]),
    hint('选择外观后立即生效，无需保存。跟随系统会自动切换浅色与深色。')));
  screen.syncTheme=()=>choices.querySelectorAll('button').forEach(node=>node.setAttribute('aria-pressed',String(node.dataset.theme===root.dataset.theme)));
  return screen;
}

function otaForm(initial) {
  const localUpload = initial.localUpload === true;
  let latest = initial;
  let reading = false;
  let outcome = '';
  if (!updateRecovery && ['installing','preparing'].includes(initial.state?.phase))rememberInstall(initial);
  const note = outlet();
  const source = select('source',{proxy:'国内加速 · gh-proxy.com',github:'GitHub 直连'},initial.source || 'proxy');
  let sourceEdited = false;
  source.addEventListener('change',()=>{sourceEdited=true;});
  const releaseNotes=el('div',{class:'update-notes'});
  const phaseLabel=el('div',{class:'update-phase','aria-live':'polite'});
  const title=el('h2',{}), metadata=el('p',{class:'update-meta'});
  const installed=el('span',{class:'update-installed'});
  const progressText=el('span',{}), percent=el('strong',{});
  const fill=el('div',{class:'update-fill'});
  let releaseKey='';
  const keep=el('input',{name:'firmware-policy',type:'radio',value:'keep','aria-label':'保留 Sios 设置'});
  const reset=el('input',{name:'firmware-policy',type:'radio',value:'reset','aria-label':'恢复默认设置'});
  const verifiedImage=()=>/^[a-f0-9]{64}$/.test(latest.release?.sha256||'');
  const selectedPolicy=()=>latest.state?.phase==='ready'&&verifiedImage()&&installPolicy?.digest===latest.release.sha256?installPolicy.mode:null;
  const progress = el('progress',{max:1,value:0,hidden:true,'aria-label':'固件下载进度'});
  const check = button('检查更新',()=>apply(check,note,async ()=>{
    outcome = '';
    source.disabled=true;
    try {
      if (source.value !== latest.source) await call('ota',{action:'source',source:source.value});
      sourceEdited=false;
      await call('ota',{action:'check'}); await read();
    } finally { availability(); }
  }),{primary:true});
  const download = button('下载更新',()=>apply(download,note,async ()=>{
    outcome = '';
    await call('ota',{action:'download'}); await read();
  }),{primary:true});
  const install = button('安装固件',async ()=>{
    const mode=selectedPolicy();if(!mode||!canInstall()||updateRecovery)return;
    const preserve = mode==='keep', target = latest.release?.version || '本地固件';
    const slot = feature('swrt') && latest.release?.local ? '请核对本地固件来源和 SHA256，安装后系统将重启。' : feature('swrt') ? '更新源提供原版 SWRT 固件，安装后会移除本地 Sios 和 RM550V-GL 定制。' : localUpload ? 'A、B 两槽将写入同一份系统。' : '';
    const digest = latest.release?.sha256;
    if(!await confirm('安装固件',
      '当前版本 '+(latest.currentLabel || latest.current || '未知')+' → '+target+'。'+slot+
      (preserve ? '将保留 Sios 用户设置。软件商店安装的插件需要重新安装。' : '本次不保留现有配置，网络和管理设置将使用新固件默认值，重启后可能需要重新连接和配置。')+
      '安装期间请保持供电，完成后设备会自动重启。',preserve ? '保留配置并安装' : '不保留配置并安装',true)) return;
    if (latest.release?.sha256 !== digest || selectedPolicy()!==mode || !canInstall() || updateRecovery) {
      note.textContent='待安装固件状态已变化，请检查最新状态后再确认。';return;
    }
    await apply(install,note,async()=>{
      outcome = '';
      installPolicy=null;
      keep.checked=reset.checked=false;
      try { rememberInstall(latest,preserve); }
      catch { throw new Error('浏览器无法暂存升级记录，请允许此站点使用会话存储后再安装。'); }
      availability();
      try { await call('ota',{action:'install',sha256:digest,keep:preserve}); }
      catch (error) {
        if(error.code==='session')throw error;
        if (!['offline','rpc','unavailable'].includes(error.code)) { finishRecovery(); throw error; }
      }
      display();
    });
    if (updateRecovery) display();
  },{danger:true,primary:true});
  const review=button('核实升级结果',async()=>{
    const pending=updateRecovery;
    if(!pending || !await confirm('核实升级结果','请先在设备上核对当前版本，并确认固件安装已结束。继续后会重新读取设备状态。','已核实，读取状态'))return;
    await apply(review,note,async()=>{
      if(!await read() || !frame.isConnected || updateRecovery!==pending)return;
      if(!latest.current || !['ready','idle','available','current'].includes(latest.state?.phase)){
        note.textContent='设备尚未返回可核实的空闲状态，请稍后再读取。';return;
      }
      finishRecovery();installPolicy=null;
      outcome='已人工核实，当前固件 '+latest.current+'。再次安装时需重新选择配置并确认。';
      display();
    });
  });
  const policyOptions=[
    [keep,'保留 Sios 设置','沿用网络、账户和设备设置。商店插件需重新安装。'],
    [reset,'恢复默认设置','清除现有配置。重启后需重新连接并设置网络。']
  ];
  const choices=el('fieldset',{class:'update-policies'},el('legend',{},'升级后的配置'),
    el('div',{class:'policy-list'},(initial.keepConfig===false?policyOptions.slice(1):policyOptions).map(([input,title,detail])=>{
      const description=el('small',{id:'policy-'+input.value+'-detail'},detail);
      input.setAttribute('aria-describedby',description.id);
      return el('label',{class:'update-policy'},el('span',{},el('strong',{},title),description),input);
    })));
  choices.addEventListener('change',event=>{
    if(![keep,reset].includes(event.target)||latest.state?.phase!=='ready')return;
    installPolicy={digest:latest.release?.sha256,mode:event.target.value};availability();
  });
  const invalidImage=hint('设备尚未提供有效的固件校验值，不能安装。请重新检查固件。');
  const backup=el('a',{class:'btn',href:'#system/backup?from=update'},icon('hard-drive'),'先备份当前配置');
  const installation=card('安装设置',invalidImage,choices,el('div',{class:'install-actions'},backup,install));
  const sourceNote=el('p',{class:'hint',hidden:!localUpload});
  function optionLabel(name,glyph,detail){
    return el('div',{class:'update-option-label'},
      el('span',{class:'setting-symbol','data-glyph':glyph},icon(glyph)),
      el('span',{class:'setting-copy'},el('span',{class:'setting-title'},name),detail));
  }
  source.setAttribute('aria-label','下载来源');
  const sourceForm=el('form',{class:'update-option',id:'update-source'},
    optionLabel('下载来源','globe',el('small',{},'国内加速优先使用 gh-proxy.com，失败时自动直连 GitHub。')),
    el('div',{class:'update-source-control'},source),sourceNote);
  const meter=el('div',{class:'update-meter'},
    el('div',{class:'update-stats'},progressText,percent),
    progress,el('div',{class:'update-track','aria-hidden':'true'},fill));
  const toolbar=el('div',{class:'update-toolbar'},installed,check,review);
  const overviewCard=card(null,
    el('div',{class:'update-heading'},el('span',{class:'app-icon'},brandLogo()),
      el('div',{class:'setting-copy'},title,metadata),phaseLabel),
    meter,releaseNotes,note,el('div',{class:'update-action'},download));
  overviewCard.classList.add('update-overview-card');
  installation.classList.add('update-install-card');
  const currentTask=el('div',{class:'update-workspace'},toolbar,overviewCard,installation);
  const fileInput = localUpload ? el('input',{type:'file',accept:feature('swrt')?'.img.gz,application/gzip':'.bin,.tar,application/octet-stream',hidden:true}) : null;
  const fileName = localUpload ? el('strong',{class:'update-file-name',dir:'auto'},'') : null;
  const fileDetail = localUpload ? el('small',{},(feature('swrt')?'请选择光影猫一代与当前文件系统相同的 sysupgrade.img.gz':'支持 .bin 和 .tar 格式的系统升级包')) : null;
  const chooseFile = localUpload ? button('选择文件',()=>fileInput.click()) : null;
  const filePicker=localUpload ? el('div',{class:'update-file-info','aria-live':'polite'},fileName,fileDetail) : null;
  function showSelectedFile(){
    const file=fileInput.files?.[0];
    fileName.textContent=file?.name || '';
    fileName.title=file?.name || '';
    fileDetail.textContent=file ? ' · '+bytes(file.size) : (feature('swrt')?'请选择光影猫一代与当前文件系统相同的 sysupgrade.img.gz':'支持 .bin 和 .tar 格式的系统升级包');
    chooseFile.textContent=file ? '重新选择' : '选择文件';
  }
  const localNote = localUpload ? outlet() : null;
  const upload = localUpload ? button('上传并校验',()=>apply(upload,localNote,async()=>{
    const file=fileInput.files?.[0];
    if(!file || !latest.allowed)return;
    if(!file.size || file.size>latest.max_bytes)throw new Error('文件大小超出设备支持范围。');
    availability();
    localNote.textContent=feature('swrt')?'正在检查光影猫机型、分区和固件兼容性…':'正在上传并检查启动镜像、根文件系统和当前槽位…';
    try {
      await uploadFirmware(file);
      fileInput.value='';
      showSelectedFile();
      await read();
      localNote.textContent=feature('swrt')?'请核对 SHA256 · '+latest.release?.sha256:'预检通过。';
    } finally { availability(); }
  }),{primary:true}) : null;
  const discard = localUpload ? button('移除暂存文件',()=>apply(discard,localNote,async()=>{
    availability();
    await call('ota',{action:'discard'});
    await read();
    localNote.textContent='暂存文件已移除。';
  })) : null;
  const options=card('更新选项',sourceForm,localUpload ?
    el('div',{class:'update-option',id:'update-local'},
      optionLabel('本地升级','hard-drive',filePicker),
      el('div',{class:'update-file-actions'},chooseFile,upload,fileInput),
      el('div',{class:'actions update-local-secondary'},discard),localNote) :
    settingRow('本地升级',luci+'admin/system/flash','hard-drive','LuCI'));
  options.classList.add('update-options');
  fileInput?.addEventListener('change',()=>{
    showSelectedFile();
    availability();
  });
  const frame = settingsPage(currentTask,options);
  frame.dataset.operation='firmware';
  frame.classList.add('firmware-page');
  function canInstall(){return localUpload ? latest.allowed===true : latest.eligible!==false;}
  function availability() {
    const phase=latest.state?.phase;
    const locked=!!updateRecovery || ['checking','downloading','verifying','preparing','installing'].includes(phase);
    const pending=!!frame.querySelector('[data-pending]');
    source.disabled=check.disabled=locked||pending||(localUpload&&(!latest.online||!latest.allowed));
    choices.disabled=locked||pending||!canInstall()||!verifiedImage();
    download.disabled=locked||pending||latest.eligible===false;
    install.disabled=locked||pending||!canInstall()||!selectedPolicy();
    if(localUpload){
      chooseFile.disabled=fileInput.disabled=locked||pending||!latest.allowed;
      upload.disabled=fileInput.disabled||!fileInput.files?.length;
      discard.hidden=!(latest.release?.staged || latest.release?.local) || latest.state?.phase==='installing';
      discard.disabled=fileInput.disabled;
      sourceNote.textContent=latest.online ? '' : (latest.online_reason || '在线更新源暂不可用。');
      sourceNote.hidden=!sourceNote.textContent;
    }
  }
  const activePhases=['checking','downloading','verifying','preparing','installing'];
  function versionMismatch(){
    return !!updateRecovery?.before && latest.current && latest.current!==updateRecovery.before && latest.current!==updateRecovery.target && !activePhases.includes(latest.state?.phase);
  }
  function unverifiedRestart(){
    return !!(updateRecovery?.bootId && latest.bootId && latest.bootId!==updateRecovery.bootId && !updateRecovery.target);
  }
  function needsReview(){
    return updateRecovery && (unverifiedRestart() || versionMismatch() || Date.now()-updateRecovery.started>=recoveryWindow || Date.now()<updateRecovery.started);
  }
  function recoveryNotice(){
    if(unverifiedRestart())return '设备已重启，当前报告 '+(latest.currentLabel||latest.current||'的版本未知')+'。请核实本地固件的升级结果。';
    if(versionMismatch())return '设备已恢复连接，版本为 '+latest.current+'；未确认已安装目标固件，请核对。';
    if(needsReview())return '升级结果仍待核实，已暂停自动查询。请核对设备当前版本和安装状态。';
    return '正在确认升级结果，等待设备重启并恢复连接；不会重复提交安装。';
  }
  let mounted=false,timer=0,waitingForBoot=false;
  function showReview(){
    review.hidden=false;
    meter.hidden=true;
    currentTask.dataset.phase='review';
    phaseLabel.textContent='请核实升级结果';
    note.textContent=recoveryNotice();
  }
  function scheduleRead(){
    clearTimeout(timer);
    if(!mounted || reading || document.hidden)return;
    if(needsReview()){showReview();return;}
    if(updateRecovery||activePhases.includes(latest.state?.phase))timer=setTimeout(poll,2200);
  }
  async function poll(){
    if(!mounted||document.hidden)return;
    if(needsReview()){scheduleRead();return;}
    if(isBusy()){scheduleRead();return;}
    reading=true;
    try{await read();}
    catch(error){
      if(!mounted)return;
      fail(error);
      if(error.code!=='session'){
        if(updateRecovery){waitingForBoot=true;display();}
        note.textContent=updateRecovery?'等待设备恢复连接；升级结果尚未确认，请勿重复安装。':'更新状态读取失败，正在重试。';
        showFreshness(error);
      }
    }finally{reading=false;scheduleRead();}
  }
  sourceForm.refreshAvailability=availability;
  function display() {
    const phase = latest.state?.phase || 'idle';
    const release=latest.release;
    const current=latest.current || latest.currentLabel || '—';
    const target=release?.local ? '本地固件' : release?.version;
    const reconnecting=updateRecovery && (waitingForBoot || !['preparing','installing'].includes(phase));
    const stage=needsReview()?'review':reconnecting?'recovery':phase;
    const busy=activePhases.includes(stage)||stage==='recovery';
    const showTarget=target && ['available','downloading','verifying','ready','preparing','installing','recovery'].includes(stage);
    if(currentTask.dataset.phase!==stage){
      currentTask.dataset.phase=stage;
      phaseLabel.textContent=({review:'请核实升级结果',recovery:'等待设备重连',ready:'校验通过，等待安装'})[stage] || otaLabels[stage] || '待检查';
    }
    installed.textContent='当前版本 '+current;
    const version=showTarget?target:(latest.currentLabel || current);
    title.textContent=(release?.local && showTarget) || /^Sios\b/i.test(version) ? version : 'Sios '+version;
    check.hidden=busy || !!updateRecovery;
    check.textContent=['available','ready'].includes(stage)?'重新检查':'检查更新';
    if(!selectedPolicy()){
      installPolicy=phase==='ready' && verifiedImage() && latest.keepConfig===true
        ? {digest:release.sha256,mode:'keep'} : null;
    }
    keep.checked=installPolicy?.mode==='keep';reset.checked=installPolicy?.mode==='reset';
    releaseNotes.hidden=!release || !!release.local || !release.notes || !showTarget;
    const rawDate = release?.published_at;
    const timestamp = Date.parse(rawDate);
    const published = /^\d{4}-\d{2}-\d{2}$/.test(rawDate ?? '') && Number.isFinite(timestamp)
      ? rawDate.replaceAll('-', '/') : Number.isFinite(timestamp)
      ? new Date(timestamp).toLocaleDateString('zh-CN') : '';
    metadata.textContent=showTarget ?
      [published,release?.size?bytes(release.size):''].filter(Boolean).join(' · ') : '系统固件';
    const nextKey=String(release?.notes || '').slice(0,16000);
    if(nextKey!==releaseKey){
      releaseNotes.replaceChildren(el('strong',{},'更新内容'),el('p',{},nextKey));
      releaseKey=nextKey;
    }
    progress.hidden=stage!=='downloading';
    meter.hidden=!busy;
    const total=release?.size;
    const downloaded=latest.downloaded_bytes;
    const knownSize=Number.isSafeInteger(total) && total>0;
    const knownAmount=Number.isSafeInteger(downloaded) && downloaded>=0;
    const measured=phase==='downloading' && knownSize && knownAmount && downloaded<=total;
    progress.max=knownSize?total:1;
    if(measured)progress.value=downloaded;
    else progress.removeAttribute('value');
    meter.toggleAttribute('data-measured',measured);
    fill.style.transform=measured?'translateX('+(100*downloaded/total-100)+'%)':'';
    percent.textContent=measured?Math.floor(100*downloaded/total)+'%':'';
    progressText.textContent=({
      checking:'正在查询可用版本…',
      downloading:knownAmount?'已下载 '+bytes(downloaded)+(measured?' / '+bytes(total):''):'等待设备报告下载进度',
      verifying:'正在核对固件完整性，校验完成后可选择安装方式。',
      preparing:'正在准备安装，请保持设备供电。',
      installing:'请勿断电，安装完成后设备将自动重启。',
      recovery:'正在确认设备启动状态…'
    })[stage] || '';
    download.hidden = !!updateRecovery || phase !== 'available';
    install.hidden = !!updateRecovery || phase !== 'ready' || !verifiedImage();
    invalidImage.hidden=verifiedImage();choices.hidden=!verifiedImage();
    installation.hidden=phase!=='ready'||!!updateRecovery;
    check.classList.remove('btn-primary');
    if(!sourceEdited)source.value=latest.source||source.value;
    availability();
    review.hidden=!needsReview();
    const message=latest.state?.message;
    const routine=['检查 GitHub 上的签名固件。','正在检查签名更新清单。','找到可用的签名固件。','正在下载并验证固件。','正在校验固件。','当前版本已是最新。','正在安装固件，等待设备重启。'];
    note.textContent = updateRecovery && !['preparing','installing'].includes(stage) ? recoveryNotice() :
      outcome || (!routine.includes(message) && message) || (phase==='available' && latest.eligible===false ? '当前设备不满足在线升级条件。' : '');
    scheduleRead();
  }
  function updateOta(value) {
    waitingForBoot=false;
    latest = value;
    if(latest.state?.phase==='failed'){
      if(updateRecovery)finishRecovery();
      outcome=latest.state?.message || '设备报告系统更新失败。';
    } else if(updateRecovery && latest.current && !['installing','preparing'].includes(latest.state?.phase)){
      const rebooted=updateRecovery.bootId && latest.bootId && latest.bootId!==updateRecovery.bootId;
      if(rebooted && updateRecovery.target && latest.current===updateRecovery.target){
        const keep=updateRecovery.keep;
        finishRecovery();
        outcome='设备已从更新后的系统启动，当前固件 '+latest.current+'。'+
          (keep ? (latest.settingsRestored ? 'Sios 设置已恢复。' : '尚未确认 Sios 设置恢复，请核对。') : '');
      }
    }
    display();
  }
  let request=null;
  function read(){
    if(!request)request=call('ota_status').then(value=>{
      if(!mounted||!frame.isConnected)return false;
      updateOta(value);recordOtaRead();return true;
    }).finally(()=>{request=null;});
    return request;
  }
  frame.mount=()=>{mounted=true;document.addEventListener('visibilitychange',scheduleRead);scheduleRead();};
  updateOta(initial);
  frame.readFirmware = read;
  frame.refreshAvailability = availability;
  frame.dispose=()=>{mounted=false;clearTimeout(timer);document.removeEventListener('visibilitychange',scheduleRead);};
  return frame;
}

return {page:system,clearPreferences:()=>{installPolicy=null;}};
}

