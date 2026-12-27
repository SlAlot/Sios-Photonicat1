"""Local synthetic Sios. No router, network probes or persistent device writes."""
import argparse
from copy import deepcopy
from threading import RLock
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import mimetypes
from pathlib import Path
import re
import secrets
from urllib.parse import urlsplit, parse_qs

ROOT = Path(__file__).resolve().parents[1]
WEB = (ROOT/'web').resolve()


def load(path):
    return json.loads((ROOT/path).read_text(encoding='utf-8'))


def error(code, message):
    return {'ok': False, 'error': {'code': code, 'message': message}}


def ok(data):
    return {'ok': True, 'data': deepcopy(data)}


class Device:
    def __init__(self, readonly=False):
        self.data = {k:v[1] for k,v in load('api/examples.json').items()}
        self.schema = {r['method']:r for r in map(json.loads,(ROOT/'api/v1.jsonl').read_text('utf-8').splitlines()) if 'acl' in r}
        self.data['overview'] = load('tools/overview.json')
        self.data['overview']['radio']['modemId'] = 'slot0'
        self.data['cellular'].update(radio=self.data['overview']['radio'], capabilities={
            'sms':True, 'smsSend':True, 'smsSection':'slot0', 'neighbors':True, 'quota':True})
        self.data['sms_list']['messages']=[dict(id='demo1',phone='10000',content='这是一条本地模拟短信。',box='inbox')]
        self.data['dns'].update(supported=True,mode='automatic')
        self.data['wireless'] = [dict(self.data['wireless'][0], **dict(row,section='main'+row['band'],
                                  config_revision='r1')) for row in self.data['overview']['lan']['wireless']]
        self.data['wifi_power']['profiles']=[dict(row,profile_enabled=True,radio_enabled=True) for row in self.data['wireless']]
        self.kinds=load('api/config.json')
        methods=[k for k,v in self.schema.items() if not readonly or v['mode']=='read' or k=='logout']
        self.data['capabilities']=dict(api=1,methods=methods,bands=['2g','5g','6g'],
            features=['traffic','clients','ports','topology','buttons','lights','usb','integrated','signaling_export'],
            kinds=[] if readonly else list(self.kinds))
        self.tasks={}
        self.settings={}
        self.sessions=set()
        self.records=[dict(time='10:00',direction='DL',protocol='Demo',summary=f'Demo event {i+1}') for i in range(105)]
        self.data['signaling_status'].update(generation='1',count=len(self.records))
        self.lock=RLock()
        self.calls=[]
        self.generations={}

    def submit(self, owner, a):
        kind, ident = a.get('kind'),a.get('id','')
        if kind not in self.data['capabilities']['kinds'] or not re.fullmatch('[a-fA-F0-9]{32}',ident):
            return error('invalid_input','请检查配置类型或任务编号。')
        jobs=self.tasks.setdefault(owner,{})
        if ident in jobs:
            return ok(jobs[ident])
        body=json.loads(a['payload'])
        if not isinstance(body,dict):
            return error('invalid_input','配置必须是对象。')
        dest={'ipv6_lan':'ipv6','ipv6_wan':'ipv6','wan':'wired','timezone':'system_time',
              'dhcp_lease':'lan','modem_profile':'cellular','port':'wired','wifi_radio':'wifi_radios'}.get(kind,kind)
        target=self.data.get(dest,{})
        if target.get('revision') and a.get('revision')!=target['revision']:
            return error('conflict','配置已更新，请重新读取。')
        safe={k:v for k,v in body.items() if k not in ('token','password','key','secret','profiles','private_key','psk')}
        self.settings[kind]=safe
        if kind in ('ipv6_lan','ipv6_wan'):
            target[kind[5:]].update(safe)
        elif kind=='wifi_power':
            for group in (target['profiles'],self.data['wireless'],self.data['overview']['lan']['wireless']):
                for row in group:
                    if body.get('section') in (row.get('section'),'main'+row['band']):
                        row.update(enabled=body['enabled'],active=body['enabled'],profile_enabled=body['enabled'])
        elif kind=='wifi_radio' and 'mode' in body:
            radio=next(r for r in target['radios'] if r['id']==body['radio'])
            if body['channel'] not in radio['modes'].get(body['mode'],[]):
                return error('invalid_input','信道不可用')
            radio.update(mode=body['mode'],channel=body['channel'])
        elif kind=='wifi':
            for item in body.get('profiles',[body]):
                for row in self.data['wireless']:
                    if row.get('section')==item.get('section') and item.get('ssid'):
                        row['ssid']=item['ssid']
                        row['security']=item.get('security',row.get('security'))
        elif kind=='timezone':
            target['name']=safe['zone']
        else:
            target.update(safe)
        if 'revision' in target:
            target['revision']=secrets.token_hex(4)
        jobs[ident]=dict(id=ident,state='applied',kind=kind)
        return ok(dict(id=ident,state='applying'))

    def request(self,owner,method,a):
        self.calls.append(method)
        if len(self.calls)>4096:
            del self.calls[:2048]
        if method not in self.data['capabilities']['methods']:
            return error('unsupported','当前模拟设备未开放该操作。')
        schema=self.schema[method]['args']
        if any(k not in schema or type(v) is not (bool if schema[k]=='bool' else str) for k,v in a.items()):
            return error('invalid_input','字段名或类型错误。')
        if method=='logout':
            self.sessions.discard(owner)
            self.tasks.pop(owner,None)
            self.generations.pop(owner,None)
        if method=='config_submit':
            return self.submit(owner,a)
        if method=='config_status':
            jobs=self.tasks.get(owner,{})
            if 'id' not in a:
                return ok(next(reversed(jobs.values()),{'state':'idle'}))
            return ok(jobs[a['id']]) if a['id'] in jobs else error('not_found','任务不存在。')
        if method=='setup_progress':
            if a['expected']!=str(self.data['setup_status']['step']):
                return error('conflict','引导进度已变化。')
            self.data['setup_status']['step']=self.data['overview']['setup_step']=int(a['step'])
            return ok(self.data['setup_status'])
        if method=='reboot_schedule_save':
            self.data['reboot_schedule'].update(a)
            return ok(self.data['reboot_schedule'])
        if method=='sms_forward_configure':
            target=self.data['sms_forward_settings']
            target.update({k:a[k] for k in ['enabled','interval'] if k in a})
            target['tokenSet']=False if a.get('clearToken') else bool(a.get('token') or target.get('tokenSet'))
            if a.get('clearToken'):
                target['enabled']=False
            return ok(target)
        if method=='hardware_save':
            self.data['hardware_status'].update(json.loads(a['payload']))
            return ok(self.data['hardware_status'])
        if method=='sms_delete':
            ids=set(a['ids'].split(','))
            inbox=self.data['sms_list']
            inbox['messages']=[r for r in inbox['messages'] if r.get('id') not in ids]
        if method=='sms_send':
            ident=secrets.token_hex(3)
            self.data['sms_list']['messages'].append(dict(id=ident,phone=a['recipient'],content=a['content'],box='outbox'))
            return ok({'id':ident})
        if method=='overview' and a.get('clients_only')=='1':
            return ok(self.data['overview']['lan'])
        status=self.data['signaling_status']
        if method=='signaling_packets':
            if a.get('generation',status['generation'])!=status['generation']:
                return error('conflict','请刷新记录。')
            start,limit=int(a.get('offset','0')),int(a.get('limit','50'))
            if start<0 or not 1<=limit<=200:
                return error('invalid_input','分页参数无效。')
            self.generations[owner]=status['generation']
            return ok(dict(generation=status['generation'],packets=self.records[start:start+limit],more=start+limit<len(self.records)))
        if method in ('signaling_start','signaling_stop'):
            status['active']=method=='signaling_start'
        if method=='signaling_clear':
            if status['active']:
                return error('busy','请先停止记录。')
            self.records.clear()
            status.update(count=0,generation=str(int(status['generation'])+1))
        return ok(self.data[method])

    def rpc(self,req):
        sid,obj,method,args=req['params']
        code,result=0,{}
        if obj=='session' and method=='login':
            # Never authenticate or store submitted credentials.
            sid=secrets.token_hex(16)
            self.sessions.add(sid)
            result={'ubus_rpc_session':sid}
        elif sid not in self.sessions:
            code=6
        elif obj=='session' and method=='access':
            result={'access':args.get('function') in self.data['capabilities']['methods']}
        elif obj=='sios':
            result=self.request(sid,method,args)
        else:
            code=3
        return dict(id=req['id'],jsonrpc='2.0',result=[code,result])


class Handler(BaseHTTPRequestHandler):
    def log_message(self,*args):
        pass

    def reply(self,status,body=b'',mime='application/json'):
        self.send_response(status)
        self.send_header('Content-Type',mime)
        self.send_header('Cache-Control','no-store')
        self.send_header('Content-Length',str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        if self.headers.get('Host')!=self.server.host or self.headers.get('Origin')!='http://'+self.server.host:
            return self.reply(403)
        if self.path!='/ubus':
            return self.reply(501)
        try:
            n=int(self.headers.get('Content-Length','0'))
            if not 0<n<=131072:
                return self.reply(413)
            req=json.loads(self.rfile.read(n))
            with self.server.device.lock:
                result=self.server.device.rpc(req)
            self.reply(200,json.dumps(result).encode())
        except (ValueError,KeyError,TypeError,AttributeError,IndexError):
            self.reply(400)

    def do_GET(self):
        if self.headers.get('Host')!=self.server.host:
            return self.reply(403)
        url=urlsplit(self.path)
        if url.path=='/cgi-bin/sios-signaling-export':
            dev=self.server.device
            token=self.headers.get('Authorization','')
            if not token.startswith('Bearer ') or token[7:] not in dev.sessions:
                return self.reply(403)
            q=parse_qs(url.query)
            if 'signaling_packets' not in dev.data['capabilities']['methods'] or dev.generations.get(token[7:])!=q.get('generation',[''])[0]:
                return self.reply(403)
            if q.get('generation')!=[dev.data['signaling_status']['generation']]:
                return self.reply(410)
            if q.get('type')==['history']:
                return self.reply(200,json.dumps(dict(packets=dev.records)).encode())
            if q.get('type')==['raw']:
                return self.reply(200,b'Synthetic data only','application/octet-stream')
            return self.reply(400)
        path=(WEB/(url.path.strip('/') or 'index.html')).resolve()
        if WEB not in path.parents or not path.is_file():
            return self.reply(404)
        body=path.read_bytes()
        if path.name=="styles.css":
            body+=b".demo-notice{position:fixed;bottom:0;left:0;background:#004db0;color:white;z-index:99999;font-size:12px;pointer-events:none}"
        if path.name=="index.html":
            body=body.replace(b'</body>','<div class="demo-notice">本地模拟 · 请勿输入真实密码或密钥</div></body>'.encode())
        self.reply(200,body,'text/javascript' if path.suffix=='.js' else mimetypes.guess_type(path.name)[0] or 'application/octet-stream')


class LocalServer(ThreadingHTTPServer):
    request_queue_size=128


def server(port=0,readonly=False):
    srv=LocalServer(('127.0.0.1',port),Handler)
    srv.host=f'127.0.0.1:{srv.server_port}'
    srv.device=Device(readonly)
    return srv


if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('--readonly',action='store_true')
    parser.add_argument('--port',type=int,default=8099)
    args=parser.parse_args()
    with server(args.port,args.readonly) as srv:
        print(f'http://{srv.host}/   Demo only. Leave the password empty.',flush=True)
        srv.serve_forever()
