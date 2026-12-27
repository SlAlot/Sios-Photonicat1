import {badge, button, card, el, hint, link, settingRow, settingsPage} from './ui.js';
import {searchInput} from './search-input.js';
import {openPluginSession, uploadSoftwarePackage} from './api.js';
import {operationNotice} from './operation-notice.js';

const tabs = {available:'可用软件包', installed:'已安装', updates:'可更新'};
const verbs = {install:'安装', upgrade:'更新', remove:'卸载', upload:'离线安装', refresh:'刷新软件源'};
const idle = (ms=800) => new Promise(resolve => setTimeout(resolve, ms));

// A package's postinst can briefly unregister ubus objects. Retry reads only.
export async function packageRead(call, method, args={}, signal) {
  for(let attempt=0;;attempt++){
    try { return await call(method,args,signal); }
    catch(error) {
      if(signal?.aborted || !['rpc','offline'].includes(error.code) || attempt>=3)throw error;
      await idle(150*(attempt+1));
      signal?.throwIfAborted();
    }
  }
}
const maxUpload = 64 * 1024 * 1024;
const isApk = file => file && /\.apk$/i.test(file.name) && file.size>0 && file.size<=maxUpload;

function packageControls(controls) {
  return el('div', {class:'package-controls'}, controls);
}

export function softwarePage({call, confirm}) {
  let tab = 'available', page = 0, readId = 0, timer, loading, active = false, disposed = false;
  let selectedFile;
  const notice = operationNotice();
  const search = searchInput('搜索软件包','搜索名称或描述','清除搜索');
  search.input.maxLength = 64;
  const list = el('ul',{class:'package-results','aria-label':'软件包列表',role:'list'});
  const empty = el('p',{class:'package-empty',hidden:true});
  const result = el('p',{class:'package-result',role:'status'});
  const output = el('pre',{class:'package-job-output'});
  const log = el('details',{class:'package-activity',hidden:true},el('summary',{},'操作日志'),output);
  const previous = button('上一页',()=>{--page; void read();});
  const next = button('下一页',()=>{++page; void read();});
  const pageLabel = el('span',{class:'package-page-number'});
  const pagination = el('nav',{class:'package-pagination','aria-label':'软件包分页',hidden:true},previous,pageLabel,next);
  const refresh = button('刷新软件源',()=>run('refresh'),{icon:'refresh-cw'});
  const filters = el('div',{class:'client-scopes package-filters',role:'group','aria-label':'软件包筛选'},
    Object.entries(tabs).map(([value,label]) => el('button',{
      type:'button','aria-pressed':String(value===tab),onclick:event=>{
        const old = filters.querySelector('[aria-pressed="true"]');
        if (event.currentTarget===old) return;
        old?.setAttribute('aria-pressed','false');
        event.currentTarget.setAttribute('aria-pressed','true');
        tab=value; page=0;
        list.replaceChildren();
        empty.hidden=true;
        pagination.hidden=true;
        void read();
      }
    },label)));

  const local = el('input',{type:'file',accept:'.apk',hidden:true});
  const selected = el('p',{class:'package-filename',role:'status'});
  const unsigned = el('input',{type:'checkbox'});
  const offline = button('离线安装',()=>{local.value='';local.click();},{icon:'download'});
  const install = button('安装软件包',()=>run('upload'),{primary:true});
  const uploadActions = el('div',{class:'package-upload-actions'},
    el('label',{class:'check-label'},unsigned,'允许未签名的软件包'),install);
  const uploadForm = el('div',{class:'package-upload',hidden:true},selected,uploadActions);
  local.addEventListener('change',()=>{
    const file=local.files[0];
    if(!file)return;
    selectedFile=file;
    const valid=isApk(file);
    selected.textContent=valid?file.name:'请选择不超过 64 MB 的 APK 文件。';
    selected.toggleAttribute('data-error',!valid);
    unsigned.checked=false;
    uploadForm.hidden=false;
    uploadActions.hidden=!valid;
    install.disabled=active||!valid;
  });

  const catalog = card('',
    el('div',{class:'package-toolbar',role:'search'},search.root,
      el('div',{class:'package-toolbar-actions'},offline,refresh),local),
    uploadForm,
    el('div',{class:'package-catalog-header'},filters,result),
    list,empty,pagination);
  catalog.classList.add('package-catalog');
  const shortcut=el('div',{hidden:true});
  const screen=settingsPage(shortcut,catalog,log);
  screen.classList.add('software-page');
  screen.dispose=()=>{
    disposed=true;
    clearTimeout(timer);
    loading?.abort();
    notice.clear();
  };

  search.input.addEventListener('input',()=>{
    clearTimeout(timer);
    timer=setTimeout(()=>{page=0;void read();},180);
  });

  function rows(data) {
    page=data.page;
    const pages=Math.max(1,Math.ceil(data.total/data.pageSize));
    pagination.hidden=pages<=1;
    pageLabel.textContent=(page+1)+' / '+pages;
    previous.disabled=page===0;
    next.disabled=page>=pages-1;
    result.textContent=data.total?data.total+' 个软件包':'';
    list.replaceChildren(...data.items.map(pkg=>{
      const installed=!!pkg.installed;
      const update=tab==='updates'&&pkg.version!==pkg.installed;
      const kind=tab==='installed'?'remove':installed?(update?'upgrade':null):'install';
      const action=kind?button(verbs[kind],()=>run(kind,pkg),{danger:kind==='remove'}):null;
      if(action){action.dataset.packageAction='';action.disabled=active;}
      return el('li',{class:'package-row'},
        el('div',{class:'package-copy'},
          el('strong',{},pkg.name),
          pkg.description?el('p',{},pkg.description):null,
          el('small',{class:'package-version'},update?pkg.installed+' → '+pkg.version:installed?pkg.installed:pkg.version)),
        action||el('span',{class:'package-installed'},'已安装'));
    }));
    empty.hidden=!!data.items.length;
    empty.textContent=empty.hidden?'':!data.catalog&&tab!=='installed'?'先刷新软件源以获取软件包列表。':
      search.input.value.trim()?'没有找到匹配的软件包。':tab==='updates'?'暂无可更新的软件包。':'暂无软件包。';
  }

  async function read() {
    loading?.abort();
    const controller=new AbortController();
    const request=++readId;
    loading=controller;
    list.setAttribute('aria-busy','true');
    result.removeAttribute('data-error');
    if(!list.childElementCount){
      empty.hidden=true;
      result.textContent='正在读取软件包…';
    }
    try{
      const data=await call('packages_list',{tab,query:search.input.value.trim(),page:String(page)},controller.signal);
      if(!disposed&&request===readId)rows(data);
    }catch(error){
      if(controller.signal.aborted||disposed)return;
      result.setAttribute('data-error','');
      result.textContent=error.message;
    }finally{
      if(request===readId)list.removeAttribute('aria-busy');
    }
  }

  function lock(locked) {
    active=locked;
    refresh.disabled=offline.disabled=unsigned.disabled=locked;
    install.disabled=locked||!isApk(selectedFile);
    for(const control of list.querySelectorAll('[data-package-action]'))control.disabled=locked;
  }

  async function waitForJob(id, action, name) {
    notice.show('pending',verbs[action]+'中…');
    while(!disposed){
      const {job}=await packageRead(call,'packages_status');
      if(disposed)return;
      if(job?.id!==id)throw new Error('任务状态已变化，请刷新软件包列表核对结果。');
      if(job.phase==='done'||job.phase==='failed'){
        output.textContent=job.message||'';
        log.hidden=!job.message;
        if(job.phase==='failed'){
          log.open=!!job.message;
          throw new Error(verbs[action]+'失败。'+(job.message?'请查看操作日志。':''));
        }
        if(job.menus_pending){
          notice.show('warning',verbs[action]+'成功，插件管理服务仍在更新');
        }else if(['install','upload','upgrade'].includes(action)){
          const plugins=await packageRead(call,'plugins_list').catch(()=>null);
          if(disposed)return;
          const apps=plugins?.items?.filter(pkg=>pkg.entries?.length)||[];
          const target=apps.find(pkg=>pkg.name===name);
          if(apps.length){
            const href=target?'#system/plugin?'+new URLSearchParams({name:target.name}):'#system/plugins';
            shortcut.replaceChildren(card('',settingRow(target?pluginName(target):'插件中心',href,'plugin-puzzle','',target?'打开插件管理页面':'查看已安装的插件')));
            shortcut.hidden=false;
          }
          notice.show('success',verbs[action]+'成功');
        }else notice.show('success',action==='refresh'?'软件源已刷新':verbs[action]+'成功');
        await read();
        return;
      }
      await idle();
    }
  }

  async function run(action, pkg) {
    if(active||action==='upload'&&!isApk(selectedFile))return;
    const file=selectedFile;
    const untrusted=unsigned.checked;
    if(action!=='refresh'){
      const detail=action==='upload'&&untrusted
        ?'此文件的签名不会作为安装条件，请确认文件来自你信任的来源。'
        :action==='remove'?'OpenWrt 会核对依赖关系后再卸载。'
          :action==='upload'?'OpenWrt 会检查签名和依赖关系。':'';
      const subject=action==='upload'?file?.name:pkg.name;
      if(!subject||!await confirm(verbs[action]+' '+subject,detail,verbs[action],action==='remove'||untrusted,screen))return;
    }
    if(disposed||active)return;
    lock(true);
    log.hidden=true;
    shortcut.hidden=true;
    try {
      notice.show('pending',action==='upload'?'正在上传软件包…':verbs[action]+'中…');
      const job=action==='upload' ? await uploadSoftwarePackage(file,untrusted) :
        await call('packages_action',{action,...(pkg?{package:pkg.name}:{})});
      if(action==='upload'){selectedFile=null;uploadForm.hidden=true;}
      if(!disposed)await waitForJob(job.id,action,pkg?.name);
    } catch(error) {
      if(!disposed)notice.show('error',error.message);
    } finally {
      if(!disposed)lock(false);
    }
  }

  screen.refreshCurrent=read;
  void read();
  void packageRead(call,'packages_status').then(async ({job})=>{
    if(disposed||active||job?.phase!=='running'||!verbs[job.action])return;
    lock(true);
    try{await waitForJob(job.id,job.action);}
    catch(error){if(!disposed)notice.show('error',error.message);}
    finally{if(!disposed)lock(false);}
  }).catch(()=>{});
  return screen;
}

function pluginName(pkg) {
  return pkg.title || pkg.entries[0]?.title || pkg.name.replace(/^luci-app-/,'');
}

export function pluginDirectory(details,call) {
  if(details.error)return settingsPage(card('',hint(details.error)));
  const all=details.data?.items||[];
  const apps=all.filter(pkg=>pkg.entries?.length);
  const page=settingsPage(
    card('可用插件界面',...(apps.length?apps.map(pkg=>
      settingRow(pluginName(pkg),'#system/plugin?'+new URLSearchParams({name:pkg.name}),'plugin-puzzle')):
      [hint('当前暂无带前端控制页面的已安装插件。')])),
    card('后台服务',
      settingRow('插件自启动管理','#system/plugin-services','power','','管理插件服务的运行状态与开机自启动')));
  page.classList.add('settings-directory');
  if(details.data?.updating){
    const controller=new AbortController();
    const note=hint('正在更新插件菜单…');
    page.prepend(note);
    page.dispose=()=>controller.abort();
    void (async()=>{
      try {
        while(!controller.signal.aborted){
          await idle();
          if(controller.signal.aborted)return;
          const status=await packageRead(call,'packages_status',{},controller.signal);
          if(status.job?.phase==='running')continue;
          const data=await packageRead(call,'plugins_list',{},controller.signal);
          if(data.updating)continue;
          if(!controller.signal.aborted)page.replaceChildren(...pluginDirectory({data},call).children);
          return;
        }
      } catch(error) {
        if(!controller.signal.aborted)note.textContent=error.message;
      }
    })();
  }
  return page;
}

function friendlyServiceTitle(pkg, service, allItems) {
  const baseTitle = pkg.title || pkg.entries?.[0]?.title;
  if (baseTitle) return baseTitle;
  const companion = allItems.find(item =>
    item.name === 'luci-app-' + pkg.name || item.name === 'luci-app-' + service);
  if (companion) return pluginName(companion);
  return pluginName(pkg);
}

function serviceRow(pkg, service, {call,confirm}, displayTitle = '') {
  const titleText = displayTitle || pluginName(pkg);
  const showSub = service !== titleText.toLowerCase() && service !== titleText;
  const runBadge = badge('检测中…', 'neutral');
  const bootBadge = badge('读取自启…', 'neutral');
  const note = el('small', {class:'plugin-service-note', role:'status', hidden:true});

  const action = async (verb, control) => {
    if (verb === 'stop' && !await confirm('停止插件服务？', '停止后「' + titleText + '」后台服务将暂停运行。', '停止服务', true, root)) return;
    controls.forEach(node => { node.disabled = true; });
    control?.setAttribute('aria-busy', 'true');
    note.hidden = true;
    try {
      const result = await call('plugin_service', {package:pkg.name, service, action:verb});
      runBadge.textContent = result.running ? '运行中' : '已停止';
      runBadge.className = 'tag ' + (result.running ? 'good' : 'neutral');
      bootBadge.textContent = result.enabled ? '开机自启：已开启' : '开机自启：已关闭';
      bootBadge.className = 'tag ' + (result.enabled ? 'good' : 'neutral');
      start.hidden = result.running;
      stop.hidden = restart.hidden = !result.running;
      enable.hidden = result.enabled;
      disable.hidden = !result.enabled;
    } catch (error) {
      note.hidden = false;
      note.textContent = error.message;
    } finally {
      controls.forEach(node => { node.disabled = false; });
      control?.removeAttribute('aria-busy');
    }
  };

  const make = (label, verb, opts = {}) => button(label, event => action(verb, event.currentTarget), opts);
  const enable = make('开启自启', 'enable', {primary:true});
  const disable = make('关闭自启', 'disable');
  const start = make('启动', 'start');
  const stop = make('停止', 'stop', {danger:true});
  const restart = make('重启', 'restart');
  const controls = [enable, disable, start, restart, stop];

  const root = el('div', {class:'plugin-service'},
    el('div', {class:'plugin-service-info'},
      el('div', {class:'plugin-service-title'},
        el('strong', {}, titleText),
        showSub ? el('code', {class:'plugin-service-id'}, service) : el('code', {class:'plugin-service-id'}, '/etc/init.d/' + service)),
      el('div', {class:'plugin-service-badges'}, runBadge, bootBadge),
      note),
    packageControls(controls));
  void action('status');
  return root;
}

export function pluginServicesPage(details, deps) {
  if(details.error)return settingsPage(card('',hint(details.error)));
  const all=details.data?.items||[];
  const owners=all.filter(pkg=>pkg.services?.length);
  if(!owners.length)return settingsPage(card('插件自启动管理',hint('当前已安装的插件不包含独立的后台自启动服务。')));
  const rows=[];
  for(const pkg of owners){
    for(const service of pkg.services){
      rows.push(serviceRow(pkg, service, deps, friendlyServiceTitle(pkg, service, all)));
    }
  }
  return settingsPage(
    card('后台服务与开机自启动',
      hint('在此统一管理第三方插件后台服务的开机自启动开关与当前运行状态。'),
      ...rows));
}

export function pluginPage(details, route, deps) {
  const pkg=details.data?.items?.find(item=>item.name===route.params.get('name'));
  if(!pkg)return settingsPage(card('',hint(details.error||'此插件未安装或已卸载。'),link('返回插件中心','#system/plugins')));
  const title=pluginName(pkg);
  if(!pkg.entries.length) {
    const page=settingsPage(pkg.services.length
      ?card('服务',...pkg.services.map(service=>serviceRow(pkg,service,deps)))
      :card('',hint('此插件暂无可用的管理页面。')));
    page.routeTitle=title;
    return page;
  }
  const screen=settingsPage();
  screen.routeTitle=title;
  screen.classList.add('plugin-page');
  const status=el('p',{class:'hint',role:'status'},'正在打开插件设置…');
  const frame=el('iframe',{class:'plugin-frame',title,hidden:true,
    sandbox:'allow-scripts allow-same-origin allow-forms allow-downloads allow-modals'});
  const routes=el('div',{class:'package-tabs plugin-tabs',role:'group','aria-label':'插件设置页面'});
  let epoch=0, disposed=false, observer;
  const shade=()=>{
    const doc=frame.contentDocument;
    if(!doc?.body)return;
    const root=document.documentElement;
    const dark=root.dataset.palette==='dark';
    doc.documentElement.setAttribute('data-darkmode',String(dark));
    doc.documentElement.style.colorScheme=dark?'dark':'light';
    const parentStyle=getComputedStyle(root);
    for(const prop of ['--paper','--ink','--secondary','--accent','--rule']) {
      doc.documentElement.style.setProperty(prop,parentStyle.getPropertyValue(prop));
    }
  };
  screen.syncTheme=shade;
  screen.dispose=()=>{disposed=true;observer?.disconnect();};

  frame.addEventListener('load',()=>{
    if(!frame.hasAttribute('src')||disposed)return;
    const doc=frame.contentDocument;
    const embedded=doc?.location.pathname.startsWith('/cgi-bin/sios-plugin-view/admin/')
      || doc?.location.pathname.startsWith('/cgi-bin/luci/admin/');
    if(!embedded||!doc.body||doc.querySelector('input[name="luci_password"]')||!doc.querySelector('script,form,#view')){
      status.textContent='暂时无法打开插件设置，请重试。';
      status.hidden=false;frame.hidden=true;retry.hidden=false;
      return;
    }
    const stylesheet=el('link',{rel:'stylesheet',href:'/plugin-frame.css?v=2'});
    doc.head.append(stylesheet);
    stylesheet.addEventListener('load',()=>{
      if(disposed||doc!==frame.contentDocument)return;
      status.hidden=true;frame.hidden=false;
      shade();
      const translate=frame.contentWindow?._;
      if(typeof translate==='function'){
        for(const node of routes.children)node.textContent=translate(node.dataset.title) || node.dataset.title;
      }
      observer?.disconnect();
      observer=new ResizeObserver(()=>{
        const height=Math.max(360,Math.ceil(doc.body.getBoundingClientRect().height));
        frame.style.height=Math.min(height+18,1100)+'px';
      });
      observer.observe(doc.body);
    },{once:true});
  });

  let current=pkg.entries.find(entry=>entry.path===pkg.landing) || pkg.entries[0];
  const retry=button('重试',()=>open(current),{icon:'refresh-cw'});
  retry.hidden=true;
  async function open(entry) {
    current=entry;
    const request=++epoch;
    frame.hidden=true;status.hidden=false;retry.hidden=true;
    status.textContent='正在打开插件设置…';
    for(const node of routes.children)node.setAttribute('aria-pressed',String(node.dataset.path===entry.path));
    try {
      await openPluginSession();
      if(disposed||request!==epoch)return;
      frame.src='/cgi-bin/sios-plugin-view/'+entry.path;
    } catch(error) {
      if(!disposed&&request===epoch){status.textContent=error.message;retry.hidden=false;}
    }
  }

  if(pkg.entries.length>1){
    for(const entry of pkg.entries){
      const tab=button(entry.title,()=>{if(current!==entry)void open(entry);});
      tab.dataset.path=entry.path;
      tab.dataset.title=entry.title;
      routes.append(tab);
    }
  } else routes.hidden=true;
  const workspace=card('',routes,status,retry,frame);
  workspace.classList.add('plugin-workspace');
  screen.append(workspace);
  screen.mount=()=>{void open(current);};
  return screen;
}
