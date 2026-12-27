"""Compile a disposable local QModem scanner test. Only AT transport is mocked.
Arguments: QModem/application/modem_scan/src, extracted image root.
"""
import subprocess, sys, tempfile
from pathlib import Path

source, root = map(lambda v: Path(v).resolve(), sys.argv[1:])
scanner = (source/'modem_scand.c').read_text()
start = scanner.index('\n{',scanner.index('static int at_command('))
end = scanner.index('\n}',start)
fixture = r'''
{
    extern const char *fake_response;
    if (strcmp(port,"fixture") || strcmp(cmd,"AT+CGMM")) return -1;
    snprintf(out, out_len, "%s", fake_response);
    return 0;
'''
code = '#define main scanner_main\n'+scanner[:start]+fixture+scanner[end:]+r'''
#undef main
#include <assert.h>
const char *fake_response;
int main(int argc, char **argv) {
    assert(argc==2);
    g.support_json=json_object_from_file(argv[1]);
    assert(g.support_json);
    const char *buses[]={"usb","pcie"};
    const char *replies[]={"RM550V-GL\r\nOK\r\n","AT+CGMM\r\n+CGMM: \"RM550V-GL\"\r\nOK","RM551E-GL\r\nOK","unknown\r\nOK"};
    struct scan_result response={0};
    sl_init(&response.valid_at_ports);
    sl_add(&response.valid_at_ports,"fixture");
    for(int i=0;i<2;i++) for(int j=0;j<4;j++){
        struct modem_profile result={0};
        fake_response=replies[j];
        int rc=detect_profile(buses[i],&response,&result);
        if(j==3){assert(rc!=0);continue;}
        assert(!rc);
        assert(!strcmp(result.name,j==2?"rm551e-gl":"rm550v-gl"));
        assert(!strcmp(result.manufacturer,"quectel"));
        assert(!strcmp(result.platform,"qualcomm"));
        sl_free(&result.modes);
    }
    sl_free(&response.valid_at_ports);
    json_object_put(g.support_json);
    puts("PASS QModem detect_profile USB/PCIe: CGMM, quoted reply, original model and unknown");
    return 0;
}
'''
with tempfile.TemporaryDirectory() as tmp:
    path=Path(tmp)
    (path/'scan.c').write_text(code)
    subprocess.run(['cc','-I',source,'-O2','-pthread','scan.c','-ljson-c','-o','test'],cwd=tmp,check=True)
    subprocess.run([path/'test',root/'usr/share/qmodem/modem_support.json'],cwd=tmp,check=True)
