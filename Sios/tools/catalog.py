"""Compact, offline API lookup. Regeneration checks executable, ACL and UI together."""
import json, pathlib, re, subprocess, sys
root=pathlib.Path(__file__).resolve().parents[1]
path=root/'api/v1.jsonl'

def encode(data):
    return json.dumps(data,ensure_ascii=False,separators=(',',':'))

def shape(value):
    if isinstance(value,dict):
        return {k:shape(v) for k,v in value.items()}
    if isinstance(value,list):
        return [shape(value[0])] if value else "array"
    return {str:"string",bool:"boolean",int:"integer",float:"number",type(None):"null"}[type(value)]

def validate(method,entry,rule):
    request,data=entry['request'],entry['data']
    assert set(rule.get('required',[]))<=request.keys(),method
    for key,kind in rule.get('response',{}).items():
        assert key in data, (method,key)
        val=data[key]
        assert ('object' if isinstance(val,dict) else 'array' if isinstance(val,list) else shape(val))==kind,(method,key)
    for key,choices in rule.get('enum',{}).items():
        assert request.get(key,data.get(key)) in choices,(method,key)
    for key,pattern in rule.get('pattern',{}).items():
        assert re.fullmatch(pattern,request.get(key,data.get(key,''))),(method,key)
    for key,(lo,hi) in rule.get('bounds',{}).items():
        assert lo<=int(request.get(key,data.get(key)))<=hi,(method,key)
    for flag in ('supported','allowed'):
        if isinstance(data,dict) and data.get(flag):
            for field in rule.get('if_'+flag,{}):
                assert field in data,(method,field)

def build():
    def read(action):
        return json.loads(subprocess.check_output([root/'target/debug/sios',action]))
    if json.loads((root/'adapters/provider.json').read_text(encoding='utf-8')) or '../adapters/openwrt/mod.rs' not in (root/'core/main.rs').read_text(encoding='utf-8'):
        sys.exit('Catalog generation and stock checks need the default adapter. Use python3 tools/check-profile.py out/my-router after staging a custom port.')
    raw, port=read('contract'),read('list')
    acl=json.loads((root/'router/sios.json').read_text(encoding='utf-8'))
    access={name:(role,mode) for role,group in acl.items() for mode in ('read','write')
            for name in group[mode]['ubus']['sios']}
    assert raw.keys()==access.keys(),raw.keys()^access.keys()
    pages={p.name:p.read_text(encoding='utf-8') for p in sorted((root/'web').glob('*.js'))}
    inputs=json.loads((root/'api/examples.json').read_text(encoding='utf-8'))
    assert inputs.keys()==raw.keys(),inputs.keys()^raw.keys()
    kinds=json.loads((root/'api/config.json').read_text(encoding='utf-8'))
    rules=json.loads((root/'api/rules.json').read_text(encoding='utf-8'))['methods']
    assert rules.keys()==raw.keys(),rules.keys()^raw.keys()
    for name,src in pages.items():
        for m in re.findall(r"""\bcall\(\s*['"]([\w-]+)['"]""",src):
            assert m in raw,(name,m)
        for k in re.findall(r"""\bconfigure\(\s*['"]([\w-]+)['"]""",src):
            assert k in kinds,(name,k)
    for name,src in pages.items():
        for fn,op in re.findall(r"(panelRead|panelControl|runPanel)\('([a-z_]+)'",src):
            rpc='panel_read' if fn=='panelRead' else 'panel_control'
            assert op in rules[rpc]['operations'],(name,rpc,op)
    def ui(m):
        return [n for n,s in pages.items() if "'"+m+"'" in s or '"'+m+'"' in s]
    out=[]
    for m,fields in raw.items():
        fields.pop('ubus_rpc_session')
        role,mode=access[m]
        args,example=inputs[m]
        assert all(k in fields and type(v)==type(fields[k]) for k,v in args.items()),m
        entry=dict(method=m,acl=role,mode=mode,compiled=m in port,
                   args={k:'bool' if type(v)==bool else 'string' for k,v in fields.items()},
                   request=args,data=example,ui=ui(m))
        rule=rules.get(m,{})
        validate(m,entry,rule)
        assert set(rule.get('requires',[]))<=raw.keys(),m
        entry['response_example_types']=shape(example)
        if 'write' in rule:assert rule['write'].split('/')[-1] in kinds,m
        if rule:entry['rules']=rule
        out.append(entry)
    for k,body in kinds.items():
        args,reply=inputs['config_submit']
        out.append(dict(method='config_submit/'+k,mode='write',kind=k,payload_example_types=shape(body),requires=['config_submit','config_status'],
                        request={**args,'kind':k,'payload':encode(body)},data=reply,ui=ui(k)))
    for name,arg in [('firmware-upload','binary'),('package-upload','binary, optional ?unsigned=1'),
                     ('modem-upload','modem + dsp, ?modem_bytes=N&dsp_bytes=M'),('plugin-view','empty')]:
        url='/cgi-bin/sios-'+name
        assert url in pages['api.js']
        out.append(dict(method=url,mode='POST',auth='Bearer',body=arg,compiled=False,ui=['api.js']))
    url='/cgi-bin/sios-signaling-export'
    assert url in pages['api.js']
    out.append(dict(method=url,mode='GET',auth='Bearer',args={'type':'raw|history','generation':'string'},compiled=False,ui=['api.js']))
    app='companion/backend/src/bin/sios-panel.rs'
    deployed=set(re.findall(r'"(/(?:health|api/[a-z_]+))"',(root/app).read_text(encoding='utf-8')))
    endpoints=json.loads((root/'companion/docs/api-contract.json').read_text(encoding='utf-8'))['endpoints']
    assert len(endpoints)==27
    for spec in endpoints.values():
        assert spec['path'] in deployed,('missing bridge route',spec['path'])
        out.append(dict(method='wlmb'+spec['path'],port=1117,mode=spec['verb'],auth=spec['auth'],
                        args=spec['params'],safe_retry=spec['safeRetry'],requires=spec.get('requires'),source=app))
        deployed.remove(spec['path'])
    assert not deployed,deployed
    return ''.join(encode(e)+'\n' for e in out)

if __name__=='__main__':
    if sys.argv[1:]==['--generate']:
        path.write_text(build(),encoding='utf-8',newline='\n')
    elif sys.argv[1:]==['--check']:
        if build()!=path.read_text(encoding='utf-8'):sys.exit('API drift. Rebuild, regenerate and review.')
    else:
        exact=sys.argv[1:2]==['--exact']
        if len(sys.argv)!=(3 if exact else 2):sys.exit('Usage: python3 tools/catalog.py [--exact] <keyword>')
        rows=list(map(json.loads,path.read_text(encoding='utf-8').splitlines()))
        hits=[e for e in rows if (sys.argv[-1]==e['method'] if exact else sys.argv[-1] in e['method'])]
        if not hits:sys.exit('No matching method')
        for e in hits:print(encode(e))
