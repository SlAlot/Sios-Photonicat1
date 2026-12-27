#include <assert.h>
#include <sys/socket.h>
#include "QmiWwanCM.c"
FILE *logfilefp;
const char *get_time(void){return "test";}
static int peer,mode;
int QmiThreadSendQMITimeout(PQCQMIMSG req,PQCQMIMSG *out,unsigned ms,const char *name){
    assert(!QmiWwanSendQMI(req));
    unsigned char buf[96];
    ssize_t n=read(peer,buf,sizeof(buf));
    assert(n>=16 && buf[4]==0 && buf[15]==QMUX_TYPE_QOS);
    free(req);
    if(!out){assert(ms==200 && buf[8]==QMICTL_RELEASE_CLIENT_ID_REQ);return 0;}
    assert(ms==500 && buf[8]==QMICTL_GET_CLIENT_ID_REQ);
    if(!mode)return -ETIMEDOUT;
    *out=calloc(1,sizeof(QCQMI_HDR)+sizeof(QMICTL_GET_CLIENT_ID_RESP_MSG));
    (*out)->QMIHdr.Length=sizeof(QCQMI_HDR)+sizeof(QMICTL_GET_CLIENT_ID_RESP_MSG)-1;
    PQMICTL_GET_CLIENT_ID_RESP_MSG r=&(*out)->CTLMsg.GetClientIdRsp;
    r->QMICTLType=QMICTL_GET_CLIENT_ID_RESP;r->TLV2Type=1;r->TLV2Length=2;
    r->QMIType=mode==1?QMUX_TYPE_WDS:QMUX_TYPE_QOS;r->ClientId=12;
    return 0;
}
int main(){
    int fds[2];assert(!socketpair(AF_UNIX,SOCK_DGRAM|SOCK_NONBLOCK,0,fds));
    cdc_wdm_fd=fds[0];peer=fds[1];
    assert(!QmiWwanGetClientID(QMUX_TYPE_QOS));
    mode=1;assert(!QmiWwanGetClientID(QMUX_TYPE_QOS));
    mode=2;assert(sios_qos_client() && qmiclientId[QMUX_TYPE_QOS]==12);
    assert(!QmiWwanReleaseClientID(QMUX_TYPE_QOS,12));
    unsigned char buf[14]={1,12,0,0,QMUX_TYPE_QOS,0,0,1,0,0x33,0,0,0};
    while(write(cdc_wdm_fd,buf,13)==13){}
    assert(QmiWwanSendQMI((PQCQMIMSG)buf)==-EAGAIN);
    assert(!qmiclientId[QMUX_TYPE_WDS]);
    puts("PASS fake QMI control: timeout, wrong service, allocation, release, busy fd, WDS unchanged");
}
