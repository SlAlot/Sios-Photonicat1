"""Exercise independent band editing against the loopback provider only."""
import os
from threading import Thread
from playwright.sync_api import sync_playwright
from demo import server
from pathlib import Path
import demo

if os.environ.get('SWRT_WEB'):
    demo.WEB = Path(os.environ['SWRT_WEB']).resolve()
with server(readonly=False) as srv, sync_playwright() as p:
    data=srv.device.data
    data['capabilities'].update(features=['swrt','photonicat'],bands=['2g','5g'],kinds=['wifi','wifi_radio','wifi_power'])
    rows=[dict(section='main'+band,band=band,ssid='Test-'+band,enabled=True,active=True,
               radio_id='r'+band,profile_enabled=True,radio_enabled=True,paired=False,security='none' if band=='2g' else 'psk2',editable=True,revision='rev-'+band,
               config_revision='r1',region_blocked=False,broadcast=True) for band in ['2g','5g']]
    data['wifi_radios']=dict(allowed=True,revision='r1',radios=[
        dict(id='r'+band,band=band,mode=mode,channel='auto',modes={mode:['auto','1' if band=='2g' else '36'],('HE40' if band=='2g' else 'VHT80'):['auto','6' if band=='2g' else '149']})
        for band,mode in [('2g','HE20'),('5g','VHT40')]])
    data['overview']['wifi_bands']=dict(enabled=False,supported=True,known=True)
    data['wifi_power']=dict(allowed=True,revision='power-only',profiles=[
        dict(row,config_revision='power-only') for row in rows])
    data['wireless']=rows
    data['overview']['lan']['wireless']=rows
    Thread(target=srv.serve_forever,daemon=True).start()
    root='http://'+srv.host+'/'
    with p.chromium.launch(channel=os.getenv('SIOS_BROWSER')) as browser:
        for width in [390,1440]:
            page=browser.new_page(viewport={'width':width,'height':844},reduced_motion='reduce')
            page.route('**/*',lambda r:r.continue_() if r.request.url.startswith(root) else r.abort())
            errors=[]
            page.on('pageerror',lambda e:errors.append(str(e)))
            page.set_default_timeout(7000)
            page.goto(root+'#wifi')
            page.get_by_role('button',name='登录',exact=True).click()
            for i,row in enumerate(rows):
                peer=rows[1-i]['ssid']
                page.goto(root+'#wifi')
                page.locator('.wifi-band-badge').first.wait_for()
                assert page.locator('.wifi-band-badge').count()==2
                assert page.locator('a[href="#wifi/pairing"]').count()==1
                page.locator('a[href="#wifi/'+row['band']+'"]').first.click()
                form=page.locator('form[data-operation=wireless]')
                ssid=form.locator('input[name=ssid]')
                assert ssid.input_value()==row['ssid']
                assert page.locator('.wifi-band-settings').count()==1 and not page.locator('.wireless-layout').count()
                assert form.locator('select[name=enabled]').is_enabled()
                assert page.locator('select[name=standard]').input_value()==('HE' if i==0 else 'VHT')
                assert page.locator('select[name=channel]').is_enabled()
                for on in (False,True):
                    for profile in data['wifi_power']['profiles']:
                        profile['config_revision']=data['wifi_power']['revision']
                    switch=form.locator('select[name=enabled]')
                    switch.select_option(str(on).lower(),force=True)
                    form.get_by_role('button',name='应用',exact=True).click()
                    page.get_by_text('已读回无线配置。',exact=True).wait_for(state='attached')
                    assert row['enabled']==on and rows[1-i]['enabled'] and not errors,errors
                    page.reload()
                    assert switch.input_value()==str(on).lower()
                print('PASS power off/on',width,row['band'])
                name='Test-'+row['band']+'-'+str(width)
                ssid.fill(name)
                form.locator('select[name=security]').select_option('psk2',force=True)
                form.locator('input[name=key]').fill('test-only-'+str(width))
                form.get_by_role('button',name='应用',exact=True).click()
                page.get_by_text('已读回无线配置。',exact=True).wait_for(state='attached')
                assert row['ssid']==name and rows[1-i]['ssid']==peer and not errors,errors
                page.reload()
                assert ssid.input_value()==name
                assert row['security']=='psk2'
                target=data['wifi_radios']['radios'][i]
                wide=target['channel']=='auto'
                bw=(['40','80'] if wide else ['20','40'])[i]
                ch=['6','149'][i] if wide else '1' if not i else '36'
                page.locator('select[name=width]').select_option(bw,force=True)
                page.locator('select[name=channel]').select_option(ch,force=True)
                page.get_by_role('button',name='应用信道设置').click()
                for _ in range(50):
                    if target['channel']==ch: break
                    page.wait_for_timeout(100)
                assert target['channel']==ch and target['mode']==['HE','VHT'][i]+bw and not errors,errors
                page.reload()
                assert page.locator('select[name=channel]').input_value()==ch
                print('PASS',width,row['band'],'open, apply, readback, reload, peer unchanged')
            for row in rows:
                row.update(paired=True,ssid='Test-Shared')
            page.goto(root+'#wifi/shared')
            page.locator('.wifi-band-settings #wifi-runtime').wait_for()
            assert page.locator('.wifi-band-settings a[href^="#wifi/radio/"]').count()==2
            assert not page.locator('.wireless-layout').count() and not errors,errors
            print('PASS',width,'shared, both radio links')
            page.close()
            for row in rows:
                row.update(paired=False,ssid='Test-'+row['band'])
    srv.shutdown()
