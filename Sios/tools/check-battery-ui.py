"""Portable battery and topology, synthetic sessions on loopback only."""
from threading import Thread
import os
from playwright.sync_api import sync_playwright
from demo import server
from pathlib import Path
import demo

if os.environ.get('SWRT_WEB'):
    demo.WEB = Path(os.environ['SWRT_WEB']).resolve()

def check(browser, width, enabled):
    with server(readonly=True) as srv:
        data=srv.device.data
        flags=['topology']+(['battery'] if enabled else [])
        data['capabilities'].update(features=flags,methods=['overview','capabilities','logout','hardware_status'],kinds=[],bands=[])
        power=dict(percent=0,external=False)
        data['overview']['power']=power
        data['hardware_status']=dict(ok=True,power=power)
        root='http://'+srv.host+'/'
        page=browser.new_page(viewport={'width':width,'height':844},reduced_motion='reduce')
        page.set_default_timeout(4000)
        errors=[]
        page.on('pageerror',lambda e:errors.append(str(e)))
        page.route('**/*',lambda r:r.continue_() if r.request.url.startswith(root) else r.abort())
        Thread(target=srv.serve_forever,daemon=True).start()
        try:
            page.goto(root+'#overview')
            page.get_by_role('button',name='登录',exact=True).click()
            page.locator('.header-tools').first.wait_for(state='attached')
            page.goto(root+'#overview/network')
            img=page.locator('.airmap-product')
            img.evaluate('img=>img.decode()')
            assert img.get_attribute('src')=='./icons/topology-device.svg'
            assert not page.locator('button[data-inspect=modem5g], button[data-policy]').count()
            assert not page.locator('a[href="#system/photonicat"]').count()
            assert bool(page.locator('.pcat-cell').count())==enabled
            if enabled:
                assert page.locator('.pcat-cell').inner_text()=='0'
                page.locator('.pcat-cell').click()
                page.get_by_text('剩余电量',exact=True).wait_for()
                assert not page.get_by_text('保存电源策略').count()
                assert not page.get_by_text('电池容量',exact=True).count()
            else:
                page.goto(root+'#system/battery')
                page.wait_for_timeout(300)
                assert not page.locator('.power-heading').count()
            assert not errors,errors
            assert page.evaluate('document.documentElement.scrollWidth<=innerWidth+1')
            print('PASS portable',width,'battery',enabled)
        finally:
            page.close()
            srv.shutdown()

with sync_playwright() as p:
    with p.chromium.launch(channel=os.environ.get('SIOS_BROWSER')) as browser:
        for width in (390,1440):
            for enabled in (False,True):
                check(browser,width,enabled)
