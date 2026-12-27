import {el,button,card} from './ui.js';

export function servicePower(kind,initial,{call,confirm,apply,onState}){
  const firewall=kind==='firewall',name=firewall?'防火墙':'动态 DNS';
  let state=initial||{},uncertain=false;
  const detail=el('small'),status=el('p',{class:'form-status',role:'status'});
  const toggle=el('button',{type:'button',class:'ios-switch',role:'switch','aria-label':name+'总开关'},el('span',{class:'switch-track','aria-hidden':'true'},el('span')));
  const refresh=button('读取最新状态',()=>void load());
  const row=el('label',{class:'switch-row'},el('span',{class:'switch-copy'},el('strong',{},name+'服务'),detail),toggle);
  const actions=el('div',{class:'form-buttons'},refresh);
  const section=card('服务状态',row,actions,status);section.classList.add('directory-wide','service-power');section.dataset.operation='network';
  const isOn=()=>firewall?state.boot&&state.running:state.boot||state.running;
  function paint(){
    const known=typeof state.boot==='boolean'&&typeof state.running==='boolean',p=state.pending;
    const checked=known&&isOn();
    toggle.hidden=!known;
    toggle.setAttribute('aria-busy', String(!!p && known && state.allowed && !uncertain));
    toggle.disabled=uncertain||!known||!state.allowed||!!p;
    toggle.setAttribute('aria-checked',String(checked));
    detail.textContent=!known?(state.reason||'尚未读取到服务状态'):p?'旧版关闭任务仍在处理':[
      firewall?(state.running?'规则已加载':'规则未加载'):(state.workers>0?`${state.workers} 个更新任务运行中`:state.running?'暂无运行中的更新任务':'更新服务已停止'),
      state.boot?'开机启动':'不开机启动',state.allowed?'':'只读'].filter(Boolean).join(' · ');
    actions.hidden=!uncertain&&known&&!p;
    onState?.(state);
  }
  function accept(s){state=s||{};uncertain=false;paint();}
  async function load(){try{const d=await call(kind);accept(d.service);status.textContent='已读取设备状态。';}
    catch{uncertain=true;paint();status.textContent='尚未取得设备状态，请恢复连接后重新读取。';}}
  function act(control,action){
    void apply(control,status,async()=>{
      if(action==='off'&&!await confirm('关闭'+name+'？',firewall?'关闭后，外网可能访问路由器和内网设备，NAT、端口转发和访客隔离可能失效。关闭会立即生效，重启后也不会自动开启。':'所有动态 DNS 更新任务将停止，重启后也不会自动启动。域名、凭据和已有 DNS 记录会保留。','关闭服务',true,control)){status.textContent='已取消，设备状态未改变。';return;}
      try{const next=await call('service_power',{service:kind,action,expected:state.expected||''});
        status.textContent='已核对设备状态。';accept(next);
      }catch(error){uncertain=true;paint();status.textContent=(error.message||'操作未确认')+' 请读取最新状态，不要重复提交。';}
    })?.finally(paint);
  }
  toggle.addEventListener('click',()=>act(toggle,isOn()?'off':'on'));
  accept(state);return section;
}
