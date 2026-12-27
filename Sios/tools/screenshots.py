"""Render the real frontend with synthetic local data. No router or external requests."""
from pathlib import Path
import os
from playwright.sync_api import sync_playwright
import json
import mimetypes

base = Path(__file__).resolve().parents[1]
web = base / "web"
out = base / "docs/screenshots"
out.mkdir(exist_ok=True, parents=True)
data = json.loads((base / "tools/overview.json").read_text(encoding="utf-8"))
sid = "1" * 32

capture={"active":False}
def route(r):
    from urllib.parse import urlsplit
    u = urlsplit(r.request.url)
    if u.hostname != "sios.test":
        return r.abort()
    if u.path == "/ubus":
        req = r.request.post_data_json
        _, obj, method, args = req["params"]
        if method=="signaling_start":
            assert args=={"filter":"standard","duration":"60"}
            capture["active"]=True
        if method=="signaling_stop":
            capture["active"]=False
        value = {"ok": True, "data": {"signaling_status":{"active":capture["active"],"count":1,"generation":"t1"},
                 "signaling_packets":{"generation":"t1","packets":[{"summary":"Demo event"}]},
                 "overview": data,"capabilities":profile,"wireless":data["lan"]["wireless"],"wired":{"runtime":{"up":True,"device":"wan-demo"}},"system_time":{"localtime":1700000000,"uptime":60},"device_identity":data["board"], "config_status": {"state":"idle"},
                 "notifications_status":{"items":[]}}.get(method, {})}
        if obj == "session" and method == "login":
            value = {"ubus_rpc_session":sid}
        return r.fulfill(json={"jsonrpc":"2.0","id":req["id"],"result":[0,value]})
    path = (web / (u.path.strip("/") or "index.html")).resolve()
    if web not in path.parents or not path.is_file():
        return r.fulfill(status=404)
    r.fulfill(body=path.read_bytes(), content_type={".js":"text/javascript",".css":"text/css"}.get(path.suffix) or mimetypes.guess_type(path.name)[0] or "application/octet-stream")

profile={"api":1,"methods":["overview","logout","capabilities","wired","wireless","system_time","device_identity","cellular","signaling_status","signaling_packets"],
         "features":["traffic","clients","ports","topology"],"bands":["2g","5g","6g"],"kinds":[]}
with sync_playwright() as p:
    browser = p.chromium.launch(channel=os.getenv('SIOS_BROWSER'))
    for name,width,height,theme in [("desktop",1440,1000,"light"),("mobile",390,844,"dark")]:
        page = browser.new_page(viewport={"width":width,"height":height},color_scheme=theme,reduced_motion="reduce")
        page.set_default_timeout(5000)
        page.on("pageerror",lambda exc: print(str(exc)))
        page.route("**/*",route)
        page.goto("http://sios.test/#overview")
        page.get_by_role("button",name="登录",exact=True).click()
        page.locator(".overview-summary").wait_for()
        page.mouse.move(0, 0)
        page.wait_for_timeout(750)
        print(page.locator("body").inner_text()[:255])
        assert page.evaluate("document.documentElement.scrollWidth<=innerWidth")
        page.screenshot(path=out/(name+".png"))
        page.goto("http://sios.test/#wifi")
        page.get_by_text("主网络",exact=True).first.wait_for()
        page.goto("http://sios.test/#system")
        page.get_by_text("日期与时间",exact=True).first.wait_for()
        assert page.get_by_text("USB 功能",exact=True).count()==0
        for path, label in [("internet/wired","wan-demo"),("system/time","2023-11-14 22:13:20"),("system/about","本机信息")]:
            page.goto("http://sios.test/#"+path)
            page.get_by_text(label,exact=True).first.wait_for()
        page.goto("http://sios.test/#internet/cellular/signaling")
        page.get_by_text("Demo event",exact=True).wait_for()
        assert page.get_by_role("button",name="开始记录").count()==0
        page.locator('.signaling-view input[type=file]').set_input_files({"name":"sample.json","mimeType":"application/json","buffer":b'{"packets":[{"summary":"Offline event"}]}'})
        page.get_by_text("Offline event",exact=True).wait_for()
        page.get_by_role("button",name="刷新状态",exact=True).click()
        page.get_by_text("Demo event",exact=True).wait_for()
        page.goto("http://sios.test/#system/usb")
        page.locator(".overview-summary").wait_for()
        page.close()
        profile0=profile
        profile={"api":1,"methods":["capabilities","overview","logout"],"features":[]}
        mini=browser.new_page(viewport={"width":width,"height":height},reduced_motion="reduce")
        mini.set_default_timeout(5000)
        mini.route("**/*",route)
        mini.goto("http://sios.test/#wifi")
        mini.get_by_role("button",name="登录",exact=True).click()
        mini.locator(".overview-summary").wait_for()
        assert mini.locator("a[data-tab=wifi],a[data-tab=internet],a[data-tab=devices],.summary-cellular,.summary-wifi").count()==0
        mini.goto("http://sios.test/#internet/cellular/signaling")
        mini.locator(".overview-summary").wait_for()
        assert mini.locator(".signaling-view").count()==0
        mini.close()
        profile={"api":1,"methods":["capabilities","overview","logout","signaling_status","signaling_start","signaling_stop"]}
        standalone=browser.new_page(viewport={"width":width,"height":height},reduced_motion="reduce")
        standalone.set_default_timeout(5000)
        standalone.route("**/*",route)
        standalone.goto("http://sios.test/#internet")
        standalone.get_by_role("button",name="登录",exact=True).click()
        standalone.locator('a[href="#internet/cellular/signaling"]').click()
        standalone.get_by_role("button",name="开始记录",exact=True).click()
        standalone.locator("dialog button[value=proceed]").click()
        standalone.get_by_text("正在记录",exact=True).wait_for()
        standalone.get_by_role("button",name="停止记录",exact=True).click()
        standalone.get_by_text("已停止",exact=True).wait_for()
        standalone.close()
        profile=profile0
    browser.close()
    print("Browser checks passed")
