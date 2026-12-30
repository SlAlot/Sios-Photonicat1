"""Run the actual scheduling component with a simulated clock and read-only RPC."""
import os
from pathlib import Path
from playwright.sync_api import sync_playwright

root = Path(os.environ['SWRT_WEB'])
[module] = root.glob('modules-*/hnat-qos.js')

def reply(route):
    name = route.request.url.rsplit('/',1)[-1]
    if name=='index.html':
        route.fulfill(content_type='text/html',body='<body></body>')
    elif name.endswith('.js') and (module.parent/name).is_file():
        route.fulfill(content_type='text/javascript',path=module.parent/name)
    else:
        route.abort()

with sync_playwright() as pw:
    browser = pw.chromium.launch(channel=os.getenv('SIOS_BROWSER'))
    for width in (390,1440):
        page = browser.new_page(viewport=dict(width=width,height=900),reduced_motion='reduce')
        page.route('**/*',reply)
        page.goto('http://fixture.invalid/index.html')
        page.evaluate("""async () => {
          const {flowAccelerationPage}=await import('./flow-acceleration.js');
          const {setFeatures}=await import('./features.js');
          setFeatures({api:1,methods:['overview','flow_acceleration','config_submit','config_status'],kinds:['flow_acceleration']});
          const data={revision:"r1",supported:true,hardware_flow_supported:false,mode:'software',running_mode:'software',
            ethernet_offload:[{port:'lanA',rx:true,tx4:false,tx6:null,tso:true,tso6:false}],proxy_policy:{protected:true}};
          const render=extra=>flowAccelerationPage({data:{...data,...extra}},{});
          const panel=render({});
          if(panel.querySelector('option[value="hardware"]') || !panel.textContent.includes('lanA') ||
             !panel.textContent.includes('软件卸载规则已加载') || !panel.textContent.includes('未知') ||
             !panel.textContent.includes('未启用')) throw Error('GMAC readback');
          const unverified=render({proxy_policy:{protected:false}});
          if(unverified.textContent.includes('软件卸载规则已加载') ||
             !unverified.textContent.includes('未确认卸载规则')) throw Error('missing rule shown as verified');
          const legacy=render({mode:'hardware',running_mode:'hardware',ethernet_offload:null});
          if(legacy.querySelector('select').value!=='software' || !legacy.textContent.includes('暂未读到') || legacy.textContent.includes('硬件卸载已启用')) throw Error('legacy offload');
          if(!render({hardware_flow_supported:true}).querySelector('option[value="hardware"]'))throw Error('hardware profile');
          setFeatures({api:1,methods:['overview','flow_acceleration']});
          const ro=render({});
          if(!ro.querySelector('select').disabled||ro.textContent.includes('应用'))throw Error('read only');
        }""")
        page.clock.install()
        page.evaluate("""async () => {
          const {qosPage}=await import('./hnat-qos.js');
          const {setFeatures}=await import('./features.js');
          setFeatures({api:1,methods:['overview','hnat_qos','hnat_qos_save']});
          const q={available:true,active:true,enabled:true,profile:'0',interactive:true,metrics:{game_flows:2}};
          window.calls=0;
          const call=async()=>{
            calls++;
            if(calls===1)throw Error('offline');
            if(calls===2)return {...q,metrics:{...q.metrics,stale:true,handshake_samples:8}};
            return {...q,interactive:false,enabled:calls===3,metrics:{game_flows:0,sampled:42}};
          };
          document.body.append(qosPage({data:q},{call,apply:()=>{throw Error('blocked write')}}));
        }""")
        label=page.locator('.acceleration-copy small')
        assert '交互保护中' in label.inner_text()
        for text in ('更新失败','数据已过期','调度运行中','已关闭'):
            page.clock.run_for(5100)
            assert text in label.inner_text(),label.inner_text()
            if text!='已关闭':
                for key in ('toggle','p1','measure'):
                    assert page.locator(f'[data-key="{key}"]').is_disabled()==(text!='调度运行中')
                assert page.locator('[data-key="refresh"]').is_enabled()
            if text=='数据已过期':
                assert page.locator('.game-heading small').inner_text()==text
                assert page.locator('.qos-live').count()==0
        page.clock.run_for(20000)
        assert page.evaluate('calls')==4
        page.evaluate("""async()=>{
          const {accelerationStats,qosLink}=await import('./hnat-qos.js');
          const {sqmPage}=await import('./sqm.js');
          const {setFeatures}=await import('./features.js');
          setFeatures({api:1,methods:['overview','hnat_qos','hnat_qos_save']});
          const q={available:true,enabled:true,active:true,profile:'0',bindings:{priority:0},wed_rx:true};
          const text=accelerationStats(q,false,'hardware').textContent;
          if(!text.includes('—')||!text.includes('高优先级'))throw Error('partial bindings');
          for(const data of [{...q,stale:true},{...q,metrics:{stale:true}}]){
            const stats=accelerationStats(data,false,'hardware').textContent;
            const panel=sqmPage({hnat_qos:data},{},null,{});
            if(stats.includes('已就绪')||!stats.includes('过期')||!qosLink(data).textContent.includes('过期')
                ||!panel.querySelector('.sq-state').textContent.includes('过期')
                ||!panel.querySelector('.sq-modes').hidden)throw Error('stale');
          }
          const {applyPolicy,qosPage}=await import('./hnat-qos.js');
          const change={expected:'on',mode:'on',expected_profile:'0',profile:'1'};
          for(const invalid of [{...q,stale:true},{...q,metrics:{stale:true}},
                {...q,profile:'2'},{...q,peer:'auto'},null]){
            let writes=0,failed=false;
            try{await applyPolicy(async m=>{if(m==='hnat_qos_save')writes++;return invalid},change);}
            catch{failed=true;}
            if(!failed||writes)throw Error('stale preflight');
          }
          const order=[];
          await applyPolicy(async m=>{
            order.push(m);
            return order.length===1?q:{...q,profile:'1'};
          },change);
          if(order.join()!=='hnat_qos,hnat_qos_save,hnat_qos')throw Error('policy readback');
          let reads=0;
          const view=qosPage({data:{...q,peer:'auto'}},{
            call:async()=>{if(++reads===1)throw Error('offline');return {...q,peer:'auto'}},
            apply:async(c,s,work)=>{try{await work()}catch(e){if(e.message!=='offline')throw e}}
          });
          document.body.replaceChildren(view);
          for(const blocked of [true,false]){
            view.querySelector('[data-key=refresh]').click();
            for(let i=0;i<6;i++)await Promise.resolve();
            for(const selector of ['select','[data-key=toggle]','[data-key=p1]'])
              if(view.querySelector(selector).disabled!==blocked)throw Error('manual recovery '+selector);
          }
          sessionStorage.setItem('sios-rpc-session','a'.repeat(32));
          const {call}=await import('./api.js');
          let count=0;
          window.fetch=async()=>{count++;return new Response(JSON.stringify({result:[0,{ok:true,data:{x:1}}]}))};
          const [a,b]=await Promise.all([call('overview'),call('overview')]);
          a.x=2;
          if(count!==1 || b.x!==1)throw Error('read isolation');
          await call('overview');
          await Promise.all([call('overview'),call('hnat_qos_save'),call('overview')]);
          await Promise.all([call('overview',{},new AbortController().signal),call('overview')]);
          if(count!==7)throw Error('stale read or shared cancellation');
        }""")
        page.close()
        print('PASS scheduling error, recovery, disabled polling',width)
    browser.close()
