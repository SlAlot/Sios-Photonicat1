"""Exercise the real aggregation form against a loopback transaction fixture."""
import json
import os
from threading import Thread

from playwright.sync_api import expect, sync_playwright

from demo import server
from pathlib import Path
import demo

if os.environ.get('SWRT_WEB'):
    demo.WEB = Path(os.environ['SWRT_WEB']).resolve()


def check(browser, theme, width, supported=True, permitted=True):
    with server(readonly=False) as srv:
        data = srv.device.data
        keys = ['wired', 'cellular', 'usb_tether']
        data['capabilities'].update(
            features=['swrt'], kinds=['aggregation'] + (['multiwan'] if permitted else []),
            methods=['overview', 'capabilities', 'aggregation', 'config_submit',
                     'config_status', 'multiwan', 'logout'])
        fixture = data['aggregation'] = dict(
            enabled=False, supported=True, revision='one',
            lines=[dict(key=k, up=True, health='online') for k in keys])
        if supported:
            fixture['order_supported'] = True
        submit = srv.device.submit

        def apply(owner, args):
            rows = {row['key']: row for row in fixture['lines']}
            result = submit(owner, args)
            body = json.loads(args['payload'])
            fixture['lines'] = [dict(rows[k], selected=k in body['lines'])
                                for k in body.get('order', keys)]
            return result

        srv.device.submit = apply
        Thread(target=srv.serve_forever, daemon=True).start()
        page = browser.new_page(color_scheme=theme, reduced_motion='reduce',
                                viewport=dict(width=width, height=860), has_touch=width < 600)
        page.set_default_timeout(5000)
        try:
            page.goto('http://' + srv.host + '/#internet/aggregation')
            page.get_by_role('button', name='登录', exact=True).click()
            toggle = page.locator('input[name=enabled]')
            save = page.locator('.settings-form button[type=submit]')
            cell = page.locator('input[name=line_cellular]')
            usb = page.locator('input[name=line_usb_tether]')
            move = page.locator('[data-line=cellular] button').first
            toggle.wait_for()
            assert bool(move.count()) == (supported and permitted)
            if supported and permitted:
                move.click()
                expect(save).to_be_enabled()
                page.locator('[data-line=cellular] button').last.click()
                expect(save).to_be_disabled()
            visible = """n => n.checked && getComputedStyle(n,'::after').content !== 'none'
                && getComputedStyle(n).backgroundColor !== getComputedStyle(n,'::after').borderBottomColor"""
            for box in [toggle, cell, usb]:
                box.tap() if width < 600 else box.click()
                box.focus()
                assert box.evaluate(visible)
                box.press('Space')
                expect(box).not_to_be_checked()
                box.press('Space')
                assert box.evaluate(visible)
                box.blur()
                assert box.evaluate(visible)
            body = dict(enabled=True, lines=['cellular', 'usb_tether'])
            if supported and permitted:
                move.click()
                body['order'] = ['cellular', 'wired', 'usb_tether']
                assert cell.evaluate(visible) and usb.evaluate(visible)
                expect(page.locator('input[name=line_wired]')).not_to_be_checked()
                expect(page.locator('.wan-order li').first).to_have_attribute('data-line', 'cellular')
                assert page.evaluate('document.documentElement.scrollWidth <= innerWidth')
                original = toggle.element_handle()
                page.get_by_role('button', name='刷新线路状态').click()
                original.wait_for_element_state('hidden')
                expect(page.locator('.wan-order li').first).to_have_attribute('data-line', 'cellular')
                assert cell.evaluate(visible) and usb.evaluate(visible)
            save.click()
            page.get_by_text('网络聚合', exact=True).last.wait_for()
            expect(save).to_be_disabled()
            expect(toggle).to_be_enabled()
            assert srv.device.settings['aggregation'] == body
            assert fixture['revision'] != 'one'
            page.reload()
            expect(cell).to_be_checked()
            expect(usb).to_be_checked()
            if 'order' in body:
                expect(page.locator('.wan-order li').first).to_have_attribute('data-line', 'cellular')
            print(theme, width, supported, permitted, 'ok')
        finally:
            page.close()
            srv.shutdown()


if __name__ == '__main__':
    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel=os.environ.get('SIOS_BROWSER') or None)
        for theme in ['dark', 'light']:
            for width in [390, 1440]:
                check(browser, theme, width)
        check(browser, 'light', 390, supported=False)
        check(browser, 'dark', 1440, permitted=False)
        browser.close()
