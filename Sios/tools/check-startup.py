"""Check the static loading screen before the application bundle is ready."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
from threading import Thread
from playwright.sync_api import sync_playwright


class Static(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


web = Path(__file__).resolve().parents[1] / 'web'
with ThreadingHTTPServer(('127.0.0.1', 0), partial(Static, directory=str(web))) as server, sync_playwright() as p:
    Thread(target=server.serve_forever, daemon=True).start()
    with p.chromium.launch(channel=os.environ.get('SIOS_BROWSER')) as browser:
        for w, h in [(1440, 900), (390, 844)]:
            for system, saved, expected in [('dark', 'light', 'light'), ('light', 'dark', 'dark'),
                                             ('dark', 'system', 'dark'), ('light', 'bad', 'light')]:
                page = browser.new_page(viewport=dict(width=w, height=h), color_scheme=system)
                page.route('**/app.js*', lambda route: route.abort())
                page.add_init_script(f"localStorage.setItem('sios-theme', '{saved}')")
                page.goto(f'http://127.0.0.1:{server.server_port}/index.html')
                page.reload()
                icon = page.locator('.sios-startup .app-icon')
                assert icon.locator(f'.logo-{expected}').is_visible()
                box = icon.bounding_box()
                assert abs(box['x'] + box['width']/2 - w/2) <= 1, box
                group = page.locator('.sios-startup-brand').bounding_box()
                area = page.locator('.sios-startup').bounding_box()
                assert abs(group['y'] + group['height']/2 - area['y'] - area['height']/2) <= 1
                assert icon.evaluate("""el => {
                    const s = getComputedStyle(el);
                    return s.backgroundColor === 'rgba(0, 0, 0, 0)' && s.boxShadow === 'none' && s.borderWidth === '0px';
                }""")
                glyph = icon.locator('.brand-logo').bounding_box()
                assert abs(glyph['x'] + glyph['width'] * 267/532 - w/2) <= 1
                assert abs(glyph['y'] + glyph['height'] * (0.5 - 23.5/532) - box['y'] - box['height']/2) <= 1
                color = page.evaluate('getComputedStyle(document.body).backgroundColor')
                assert color == ('rgb(245, 245, 247)' if expected == 'light' else 'rgb(16, 16, 18)'), color
                assert page.evaluate('document.documentElement.scrollHeight <= innerHeight')
                page.close()
                print('PASS', w, system, saved, expected)
    server.shutdown()
