"""Loopback only, synthetic board and power data."""
from demo import server
from playwright.sync_api import sync_playwright
from threading import Thread
import os, demo
from pathlib import Path
if os.environ.get('SWRT_WEB'):
    demo.WEB=Path(os.environ['SWRT_WEB']).resolve()
def check(browser,width,readonly):
    with server(readonly=readonly) as srv:
        Thread(target=srv.serve_forever,daemon=True).start()
        try:
            data=srv.device.data
            methods=['capabilities','overview','hardware_status','system_time','device_identity','wired','logout']
            methods+=['network_mode','iptv','lan','lan_vlan','sqm','upnp','wireguard','ddns','cellular','mobile_network_status','modem_action']
            methods+=['notifications_status','aggregation','multiwan','usb_tether']
            data['aggregation']=dict(supported=True,enabled=False,revision='r1',lines=[
                dict(key=key,up=True,health='online') for key in ('wired','cellular')])
            pcc=dict(rat='NR',role='pcc',channel=640000,pci=101,band='n78',active=True,dlBandwidthMHz=100)
            scc=dict(pcc,role='scc',channel=655000,pci=102)
            data['overview']['radio'].update(serving=[pcc],carriers=[pcc,scc,scc],stale=False,networkMode='5G SA')
            pcc['networkMode']='5G SA'
            data['cellular']['radio']=dict(data['overview']['radio'],model='rm550v-gl',
                neighbors=[dict(rat='NR',role='neighbor',channel=655000,pci=303,rsrp=-96,rsrq=-12,bandCandidates=["n77","n78"],sinr=None if readonly else 0)],
                neighborState=dict(status='reported'),qosState='qmiEmpty' if readonly else 'reported',
                subscription=dict(source='AT+QNWCFG="nr5g_ambr"',cqiDl=0 if readonly else 7,cqiUl=13,dlKbps=300000,ulKbps=75000),
                sessionQos=None if readonly else dict(fiveQi=9,kind='Session-AMBR'))
            data['mobile_network_status']=dict(flight=False)
            data['network_mode']=dict(role='router_config',ap=dict(target='ap',allowed=not readonly,port_carrier=True),can_switch=not readonly,revision='r1')
            data['iptv']=dict(supported=True,enabled=False,ports=['enB'],revision='r1')
            data['lan_vlan']=dict(supported=True,enabled=False,ports=['原 LAN','原 WAN'],wifi_management=True,revision='r1')
            data['ddns']=dict(supported=True,configured=False,interfaces=['wan'],revision='r1')
            data['wireguard']=dict(supported=True,configured=False,revision='r1')
            data['upnp']=dict(supported=True,enabled=False,running=False,revision='r1')
            data['sqm']=dict(supported=True,configured=False,enabled=False,lines=[],revision='r1')
            methods+=['plugins_list','wifi_radios','diagnostics']
            if not readonly:methods+=['agent_status','agent_action','diagnostic_run']
            data['plugins_list']=dict(added=2,items=[dict(name='luci-app-'+name.lower(),title=name,entries=[dict(title=name)]) for name in ('OpenClash','PassWall')])
            data['wifi_radios']=dict(allowed=not readonly,revision='r1',radios=[
                dict(id='test'+b,band=b,native_regulatory=True,effective_country='CN',country='CN',regions=[dict(code='CN')],power_choices=[10,12]) for b in ('2g','5g')])
            data['diagnostics']=dict(local=True,ping=True)
            data['agent_status']=dict(provider={},wechat={})
            if not readonly:methods+=['mobile_network_save']+['hardware_save','config_submit','config_status']
            data['capabilities'].update(methods=methods,bands=[],features=['traffic','ports','topology','clients','swrt','photonicat','battery','battery_policy','usb'],kinds=[] if readonly else ['usb_tether','aggregation','multiwan','port','wan','iptv','lan_vlan','access_point','sqm','upnp','wireguard','ddns'])
            power=dict(percent=86,raw=83,batteryMv=4070,supplyMv=4980,external=True,capacity=6800,mode='manual',reference=97,revision='b'*64,boardC=43)
            data['usb_tether']=dict(configured=False,devices=[],revision='usb1')
            data['hardware_status']=dict(ok=True,power=power,usb=dict(mode='storage',revision='rev9',output=width==1440),devices=[dict(name='USB SSD',speed=5000)],disk=dict(
                enabled=False,running=False,selected=[],interval=60,usb_awake=True,revision='f'*64,
                devices=[dict(id='serial-'+'c'*64,model='Portable SSD',name='sda',bytes=120000000000)]))
            data['overview']['radio']['model']=None if readonly else 'rm550v-gl'
            data['overview'].update(power=power,config_revision='r1',uplink=dict(carrier=False,wan_device='enA',port_mode='wan',role='wan',adaptive_available=True))
            data['wired'].update(fixed_wan_required=False,editable=True,config_revision='r1',uplink=dict(wan_device='enA',lan_device='enB',port_mode='wan',adaptive_available=True,carrier=True,lan_carrier=False))
            data['overview']['system']['traffic']=dict(todayBytes=3072,todayDownBytes=2048,todayUpBytes=1024,monthBytes=8192,monthDownBytes=8192,monthUpBytes=0)
            data['overview']['link_features']=dict(usb_tether=True)
            root='http://'+srv.host+'/'
            page=browser.new_page(viewport={'width':width,'height':844},reduced_motion='reduce')
            page.set_default_timeout(4500)
            page.route('**/*',lambda r:r.continue_() if r.request.url.startswith(root) else r.abort())
            errors=[]
            page.on('pageerror',lambda e:errors.append(str(e)))
            page.goto(root+'#overview')
            page.get_by_role('button',name='登录',exact=True).click()
            page.locator('.pcat-cell').wait_for()
            assert '86%' in page.locator('.pcat-cell').get_attribute('aria-label')
            assert page.locator('.pcat-home').count()==0
            assert page.locator('.header-tools > .pcat-cell:first-child').get_attribute('href')=='#system/photonicat'
            page.locator('.pcat-cell').evaluate("""node=>{
                const x=node.getBoundingClientRect().x;
                for(const [percent,external,state] of [[100,false,'normal'],[20,false,'low'],[21,false,'normal'],[0,true,'plug'],[86,true,'plug'],[100,true,'plug']]){
                    node.refresh({percent,external},false);
                    const box=node.getBoundingClientRect();
                    if(external){
                        const rect=cls=>node.querySelector(cls).getBoundingClientRect();
                        const bolt=rect('.cell-plug'),body=rect('.cell-body');
                        if(!bolt.width||bolt.left<rect('.cell-number').right||bolt.right>body.right||
                            bolt.top<body.top||bolt.bottom>body.bottom)throw Error('battery bolt');
                    }
                    if(node.hidden||node.dataset.state!==state||node.textContent!==String(percent)||
                        box.x!==x||box.width<44||box.right>innerWidth)throw Error('battery layout');
                }
                node.refresh(null,false);
                if(!node.hidden)throw Error('missing power');
                node.refresh({percent:60,external:false},true);
                if(!node.hidden)throw Error('stale power');
                node.refresh({percent:86,external:true},false);
            }""")
            assert page.locator('.connection-strip [data-reading-key=wired] .connection-name').inner_text()=='可配置网口'
            page.locator('.connection-strip').get_by_text('未接网线',exact=True).wait_for()
            assert page.locator('.usage-direction span:last-child').all_text_contents()==['2 KB','1 KB','8 KB','0 B'],page.locator('.usage-direction').all_text_contents()
            summary=page.locator('.signal-summary').inner_text()
            assert '2CC' in summary and '200 MHz' in summary,summary
            assert page.evaluate("""async ([p,s])=>{
                const {carrierAggregation}=await import('./display.js');
                return [[s],[p,s,s],[p,{...s,configured:true,active:false}],[p,{...s,channel:p.channel}]].map(carriers=>{
                    const g=carrierAggregation({carriers,serving:[p]},'5G SA').groups[0];
                    return [g.count,g.configuredCount,g.bandwidth.dl.mhz]
                })
            }""",[pcc,scc])==[[0,0,200],[2,0,200],[0,2,100],[0,0,100]]
            assert page.evaluate("""async ([p,s])=>{
                const {carrierAggregation,carrierBandwidthLabel}=await import('./display.js');
                const main={...p,ulBandwidthMHz:40};
                const second={...s,configured:true,ulConfigured:true,ulBandwidthMHz:20};
                return [second,{...second,active:false},{...second,ulConfigured:false},
                        {...second,ulBandwidthMHz:null}].map(row=>{
                    const {groups}=carrierAggregation({carriers:[main,row],serving:[main]},'5G SA');
                    return ['configured','active'].map(scope=>carrierBandwidthLabel(groups,'ul',scope));
                });
            }""",[pcc,scc])==[['60 MHz','60 MHz'],['60 MHz','40 MHz'],['40 MHz','40 MHz'],
                                ['已确认 40 MHz','已确认 40 MHz']]
            if (demo.WEB/'topology.js').exists():
                page.goto(root+'#overview/network')
                page.locator('.airmap-stage').wait_for()
                photo=page.locator('.airmap-product')
                photo.evaluate('img=>img.decode()')
                assert photo.evaluate('img=>getComputedStyle(img).clipPath.startsWith("polygon(")')
                assert photo.evaluate('img=>getComputedStyle(img).filter!=="none"') == (page.locator('html').get_attribute('data-palette')=='dark')
                assert photo.evaluate('img=>img.naturalWidth===1498 && img.width>img.height && getComputedStyle(img.parentElement).backgroundColor==="rgba(0, 0, 0, 0)"')
                assert page.evaluate('document.documentElement.scrollWidth<=innerWidth+1')
                if os.getenv('SWRT_PREVIEW'):
                    page.locator('.airmap-stage').screenshot(path=os.environ['SWRT_PREVIEW']+str(width)+'.png')
                page.locator('button[data-inspect=wan]').first.click()
                assert not errors,errors
            page.goto(root+'#internet/cellular/signal')
            page.locator('.signal-neighbor-card').get_by_text('PCI 303',exact=True).wait_for()
            neighbor=page.locator('.signal-neighbor-card')
            assert neighbor.locator('.signal-band').inner_text()=='n78'
            assert '候选' not in neighbor.inner_text()
            assert neighbor.locator('[data-reading="sinr"]').count()==(0 if readonly else 1)
            sub=page.locator('.signal-subscription')
            sub.get_by_text('QCI',exact=True).wait_for()
            assert sub.get_by_text('5QI',exact=True).count()==0
            sub.get_by_text('0' if readonly else '7',exact=True).click()
            sub.get_by_text('QModem · CQI DL',exact=False).wait_for()
            assert page.evaluate('document.documentElement.scrollWidth<=innerWidth+1')
            assert not errors,errors
            checks=[('system/plugins','OpenClash'),('system/debug','应用功率设置'),('system/about','Sios 版本')]
            if not readonly:checks.extend([('system/agent','模型接入'),('internet/diagnostics','开始检测')])
            for path,needle in checks+[('internet/aggregation' ,'IPv4 多连接聚合'),('system','光影猫管理'),('system/photonicat','电源与电量'),('system/usb','USB SSD'),('internet','WAN/LAN 网口'),('internet/ports','网口工作方式'),
                ('internet/mode/setup','切换为有线接入点'),('internet/lan/vlan','端口分配'),('internet/iptv','机顶盒专口'),
                ('internet/cellular/mobile-network','飞行模式'),('internet/wireguard','WireGuard 接口'),
                ('internet/sqm','固定带宽整形 · CAKE'),('internet/firewall/upnp','服务租约'),('internet/ddns','DuckDNS · IPv4')]:
                page.goto(root+'#'+path)
                page.get_by_text(needle,exact=True).first.wait_for()
                page.wait_for_timeout(200)
                assert page.url.endswith('#'+path) and not errors, (path,errors)
                assert page.evaluate('document.documentElement.scrollWidth <= innerWidth+1'),path
                if path=='system/plugins':assert page.get_by_text('PassWall',exact=True).is_visible()
                if path=='system/debug':assert page.locator('select[name=country]').count()==2
                if path=='system/about':
                    models=page.locator('dt:text-is("模组型号") + dd')
                    assert models.all_text_contents()==([] if readonly else ['RM550V-GL'])
                if path in ('system','system/about'):
                    for label in ('设备灯光','系统按键','设备标识'):
                        assert not page.get_by_text(label,exact=True).count()
                if path in ('system','internet'):
                    page.locator('.settings-directory').first.wait_for()
                    page.wait_for_timeout(6300)
                    assert page.get_by_text(needle,exact=True).first.is_visible()
                if path=='internet/aggregation':
                    toggle=page.locator('input[name=enabled]')
                    assert toggle.is_disabled()==readonly
                    if not readonly:
                        toggle.check()
                        for k in ('wired','cellular'):page.locator('input[name=line_'+k+']').check()
                        page.get_by_text('已选在线线路 2 条',exact=False).first.wait_for()
                if path=='system':
                    assert page.locator('a[href*=":8080/cgi-bin/luci/"]').count()
                if path=='system/photonicat':
                    assert page.locator('.power-heading .icon').count()==(1 if readonly else 3)
                    assert page.locator('.power-heading').evaluate_all('''nodes=>nodes.every(n=>{
                      const r=n.getBoundingClientRect(),i=n.firstElementChild.getBoundingClientRect();
                      return Math.abs(i.y+i.height/2-r.y-r.height/2)<1;
                    })''')
                    full=page.get_by_role('button',name='记录满电',exact=True)
                    cap=page.get_by_role('button',name='保存容量',exact=True)
                    if readonly:
                        assert not full.count() and not cap.count()
                    else:
                        left,right=full.bounding_box(),cap.bounding_box()
                        assert left and right and abs(left['y']-right['y'])<1
                        assert left['x']>=0 and left['x']+left['width']<right['x'] and right['x']+right['width']<=width
                        assert full.is_disabled() and cap.is_enabled()
                    if not readonly and os.getenv('SWRT_PREVIEW'):
                        page.locator('.settings-page').first.screenshot(path=os.environ['SWRT_PREVIEW']+'power-'+str(width)+'.png')
                    save=page.get_by_role('button',name='保存电源策略')
                    if readonly:assert not save.count()
                    else:
                        page.get_by_role('button',name='选择电源模式').click()
                        page.locator('dialog').get_by_text('每日定时',exact=True).click()
                        page.get_by_label('开机时间',exact=True).wait_for()
                        save.click()
                        page.get_by_role('button',name='确认保存',exact=True).click()
                        page.wait_for_timeout(450)
                        assert data['hardware_status'].get('action')=='Daily',errors
                if path=='internet/cellular/mobile-network':
                    assert page.get_by_role('switch',name='飞行模式').is_disabled()==readonly
                if path=='internet':
                    assert 'USB 网络接入与输出' not in page.locator('body').inner_text()
                if path=='system/usb':
                    assert page.locator('form.form-section select[name=usb_mode]').count()==1
                    if os.getenv('SWRT_PREVIEW') and not readonly:
                        page.locator('.settings-page').screenshot(path=os.environ['SWRT_PREVIEW']+'usb-'+str(width)+'.png')
                    selector=page.get_by_role('button',name='选择工作模式')
                    assert selector.is_disabled()==readonly
                    if not readonly:
                        selector.click()
                        for name in ['USB 对外供网','USB 转网口（LAN）']:
                            assert not page.locator('dialog').get_by_text(name,exact=True).count()
                        page.locator('dialog').get_by_text('USB 上联',exact=True).click()
                        assert not page.locator('a[href*="internet/usb/tether"]').count()
                        for label in ('线路策略','上联协议'):
                            page.get_by_text(label,exact=True).first.wait_for()
                        assert page.locator('select[name=usb_policy]').input_value()=='backup'
                        assert page.locator('select[name=usb_uplink_protocol]').input_value()=='auto'
                        assert not page.locator('select[name=usb_adb],select[name=usb_profile]').count()
                        assert not page.get_by_text('硬盘保活',exact=True).is_visible()
                        selector.click()
                        page.locator('dialog').get_by_text('USB 主机（存储与外设）',exact=True).click()
                    page.get_by_text('硬盘保活',exact=True).wait_for()
                    assert bool(page.get_by_role('button',name='保存保活设置').count())!=readonly
                if path=='internet/ports':
                    pick=page.get_by_role('button',name='选择工作方式')
                    assert pick.is_disabled()==readonly
                    if not readonly:
                        pick.click()
                        page.locator('dialog').get_by_text('固定 LAN',exact=True).click()
                        assert page.get_by_role('button',name='应用',exact=True).is_enabled()
            assert not errors,errors
            page.close()
            print('PASS SWRT',width,'readonly',readonly)
        finally:srv.shutdown()
with sync_playwright() as p:
    with p.chromium.launch(channel=os.environ.get('SIOS_BROWSER')) as b:
        for width in (390,1440):
            for readonly in (False,True):
                check(b,width,readonly)
