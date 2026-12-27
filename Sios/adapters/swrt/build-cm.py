"""Build the local QModem CM, with non-persistent APN selection for QMI."""
import hashlib, os, shutil, subprocess, sys
from pathlib import Path
from qmodem import once

source,work,dest=map(lambda p:Path(p).resolve(),sys.argv[1:])
if hashlib.sha256((source/'QMIThread.c').read_bytes()).hexdigest()!='845ecaebf9dbb796147d38f9536c5332e9b1f0f47b59c8331c08ee678c4b848f':
    raise ValueError('Check pinned QModem source revision')
work.mkdir()
for p in source.iterdir():
    if p.suffix in ('.c','.h') or p.name=='Makefile':shutil.copy2(p,work/p.name)
path=work/'QMIThread.c'
s=path.read_text()
marker='static USHORT WdsStartNwInterfaceReq('
s=once(s,marker,'''// NULL selects the vendor profile path. An empty string requests the
// network default without specifying a saved profile. A nonempty name
// is used only in Start Network, never in Modify/Create Profile.
static const char *session_apn(const PROFILE_T *profile) {
    if (profile->apn || profile->user || profile->password || profile->force_apn_set) return NULL;
    const char *name = getenv("QMODEM_RM550_SESSION_APN");
    if (!name) return NULL;
    if (strlen(name)>100 || name[strspn(name,"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz.-")])
        return "";
    return name;
}

'''+marker)
a=s.index(marker)
b=s.index('static USHORT WdsStopNwInterfaceReq',a)
w=s[a:b].replace('profile->apn','apn')
w=once(w,'    const char *profile_user =', '''    const char *session = session_apn(profile);
    const char *apn = session ? (*session ? session : NULL) : profile->apn;
    const char *profile_user =''')
w=once(w,'if (profile->profile_index && !s_is_cdma)','if (!session && profile->profile_index && !s_is_cdma)')
s=s[:a]+w+s[b:]
s=once(s,'    if (!profile->pdp)\n        return 0;', '''    if (session_apn(profile)) {
        profile->profile_index = 0;
        return 0;
    }
    if (!profile->pdp)
        return 0;''')
# Never emit the subscriber identifiers or stored profile credentials.
s=''.join(line for line in s.splitlines(True) if not ('dbg_time(' in line and any(k in line for k in ['DeviceIMSI','DeviceICCID','%s[pdp:'])))
# Use the existing CM channel only for the RM550 QMI worker.
shutil.copy2(Path(__file__).with_name('cm-qos.h'),work/'cm-qos.h')
s=once(s,'void QmiThreadRecvQMI(PQCQMIMSG pResponse) {','''static void qos_receive(PQCQMIMSG);
void QmiThreadRecvQMI(PQCQMIMSG pResponse) {
    if (pResponse && pResponse->QMIHdr.QMIType == QMUX_TYPE_QOS) {
        pthread_mutex_lock(&cm_command_mutex);
        qos_receive(pResponse);
        pthread_mutex_unlock(&cm_command_mutex);
        return;
    }''')
i=s.index('#ifdef CONFIG_REG_QOS_IND\n    else if ((pResponse->QMIHdr.QMIType == QMUX_TYPE_QOS)')
j=s.index('    else {',i)
s=s[:i]+s[j:]
i=s.index('static USHORT QosSetBindMuxDataPort(')
j=s.index('#endif //#ifdef CONFIG_GET_QOS_INFO',i)
# Keep the vendor wire encoders, omitting MuxId on native un-muxed USB.
wire=s[i:s.index('static int requestRegisterQos(',i)]
wire=once(wire,'    pMUXMsg->QosBindDataPortReq.MuxIdTlv.TLVType = 0x11;', '''    if (!profile->qmap_mode)
        return sizeof(QMI_QOS_BIND_DATA_PORT_REQ_MSG) - sizeof(pMUXMsg->QosBindDataPortReq.MuxIdTlv);
    pMUXMsg->QosBindDataPortReq.MuxIdTlv.TLVType = 0x11;''')
s=s[:i]+wire+'#ifdef CONFIG_GET_QOS_INFO\n'+s[s.index('static USHORT QosGetQosInfoReq',i):s.index('static int requestGetQosInfo',i)]+'\n#include "cm-qos.h"\n'+s[j:]
main=work/'main.c'
m=once(main.read_text(),'    request_ops->requestRegisterQos(profile);','''    int sios_qos=getenv("SIOS_QOS_SLOT") && profile->qmi_ops==&qmiwwan_qmidev_ops &&
        request_ops->requestRegisterQos && request_ops->requestGetQosInfo;
    extern int sios_qos_client(void);
    int qos_connected=0;''')
m=once(m,'        struct pollfd pollfds[] = {{signal_control_fd[1]', '''        if (sios_qos) {
            int up = IPv4ConnectionStatus==QWDS_PKT_DATA_CONNECTED ||
                     IPv6ConnectionStatus==QWDS_PKT_DATA_CONNECTED;
            if (up != qos_connected) {
                request_ops->requestRegisterQos(up ? profile : NULL);
                qos_connected=up;
            }
            struct pollfd pending[]={{signal_control_fd[1],POLLIN,0},{qmidevice_control_fd[0],POLLIN,0}};
            if (up && !profile->proxy[0] && poll(pending,2,0)==0 && sios_qos_client() &&
                poll(pending,2,0)==0) request_ops->requestGetQosInfo(profile);
        }
        struct pollfd pollfds[] = {{signal_control_fd[1]''')
main.write_text(m)
usb=work/'QmiWwanCM.c'
u=once(usb.read_text(),'    qmiclientId[QMUX_TYPE_QOS] = QmiWwanGetClientID(QMUX_TYPE_QOS);','    /* Allocate the optional client only after WDS connects. */')
u=once(u, '    QmiThreadSendQMI(ComposeQCTLMsg(QMICTL_GET_CLIENT_ID_REQ, CtlGetClientIdReq, &QMIType), &pResponse);',
'''    pResponse=NULL;
    PQCQMIMSG allocation=ComposeQCTLMsg(QMICTL_GET_CLIENT_ID_REQ, CtlGetClientIdReq, &QMIType);
    if(QMIType==QMUX_TYPE_QOS) {
        QmiThreadSendQMITimeout(allocation,&pResponse,500,__func__);
        if(!pResponse)return 0;
        UCHAR id=0;
        if(le16_to_cpu(pResponse->QMIHdr.Length)+1>=sizeof(QCQMI_HDR)+sizeof(QMICTL_GET_CLIENT_ID_RESP_MSG)){
            PQMICTL_GET_CLIENT_ID_RESP_MSG r=&pResponse->CTLMsg.GetClientIdRsp;
            if(le16_to_cpu(r->QMICTLType)==QMICTL_GET_CLIENT_ID_RESP && !r->QMIResult && !r->QMIError &&
               r->TLV2Type==1 && le16_to_cpu(r->TLV2Length)==2 && r->QMIType==QMUX_TYPE_QOS)
                id=r->ClientId;
        }
        free(pResponse);
        return id;
    } else
        QmiThreadSendQMI(allocation,&pResponse);''')
u=once(u, 'static int QmiWwanReleaseClientID(','''int sios_qos_client(void) {
    static time_t retry;
    if(qmiclientId[QMUX_TYPE_QOS])return 1;
    struct timespec now;
    if(clock_gettime(CLOCK_MONOTONIC,&now) || now.tv_sec<retry)return 0;
    retry=now.tv_sec+300;
    UCHAR cid=QmiWwanGetClientID(QMUX_TYPE_QOS);
    if(!cid){dbg_time("Sios QoS client unavailable");return 0;}
    __atomic_store_n(&qmiclientId[QMUX_TYPE_QOS],cid,__ATOMIC_RELEASE);
    dbg_time("Sios QoS client ready");
    return 1;
}

static int QmiWwanReleaseClientID(''')
u=once(u,'    QmiThreadSendQMI(ComposeQCTLMsg(QMICTL_RELEASE_CLIENT_ID_REQ, CtlReleaseClientIdReq, argv), NULL);',
'''    if(QMIType==QMUX_TYPE_QOS)
        QmiThreadSendQMITimeout(ComposeQCTLMsg(QMICTL_RELEASE_CLIENT_ID_REQ,CtlReleaseClientIdReq,argv),NULL,200,__func__);
    else
        QmiThreadSendQMI(ComposeQCTLMsg(QMICTL_RELEASE_CLIENT_ID_REQ, CtlReleaseClientIdReq, argv), NULL);''')
u=once(u,'        ret = poll(pollfds, sizeof(pollfds)/sizeof(pollfds[0]), 5000);','''        if (pRequest->QMIHdr.QMIType==QMUX_TYPE_QOS ||
            (pRequest->QMIHdr.QMIType==QMUX_TYPE_CTL &&
             (le16_to_cpu(pRequest->CTLMsg.QMICTLMsgHdr.QMICTLType)==QMICTL_GET_CLIENT_ID_REQ ||
              le16_to_cpu(pRequest->CTLMsg.QMICTLMsgHdr.QMICTLType)==QMICTL_RELEASE_CLIENT_ID_REQ) &&
             pRequest->CTLMsg.GetClientIdReq.QMIType==QMUX_TYPE_QOS)) {
            /* cm_open_dev opens O_NONBLOCK. No queue or wait on a busy fd. */
            if (poll(pollfds,1,0)!=1 || !(pollfds[0].revents & POLLOUT)) return -EAGAIN;
            size_t n=le16_to_cpu(pRequest->QMIHdr.Length)+1;
            return write(cdc_wdm_fd,pRequest,n)==(ssize_t)n ? 0 : -EIO;
        }
        ret = poll(pollfds, sizeof(pollfds)/sizeof(pollfds[0]), 5000);''')
u=once(u,'                QmiThreadRecvQMI(pResponse);','''                if(nreads<6)continue;
                if(pResponse->QMIHdr.QMIType==QMUX_TYPE_QOS){
                    UCHAR cid=__atomic_load_n(&qmiclientId[QMUX_TYPE_QOS],__ATOMIC_ACQUIRE);
                    if(nreads<13 || !cid || pResponse->QMIHdr.ClientId!=cid)continue;
                }
                QmiThreadRecvQMI(pResponse);''')
usb.write_text(u)
path.write_text(s)
target,=Path(os.environ['STAGING_DIR']).glob('target-aarch64_*/usr/include/json-c/json.h')
usr=target.parents[2]
prefix='aarch64-openwrt-linux-musl-'
flags=['-DCONFIG_GET_QOS_INFO','-Os','-ffunction-sections','-fdata-sections','-Wl,--gc-sections','-I'+str(usr/'include'),'-L'+str(usr/'lib')]
def run(*args):subprocess.run(args,check=True,cwd=work)
cc=prefix+'gcc'
run(cc,*flags,*'QmiWwanCM.c GobiNetCM.c main.c QCQMUX.c QMIThread.c util.c qmap_bridge_mode.c mbim-cm.c device.c atc.c atchannel.c at_tok.c udhcpc.c'.split(),'-o','quectel-CM-M','-lpthread','-ldl','-lrt','-ljson-c')
run(prefix+'strip','quectel-CM-M')
test=Path(__file__).with_name('cm-session-test.c').resolve()
run(cc,*flags,'-I.',test,'-static','-o','test-session')
dest.parent.mkdir(parents=True,exist_ok=True)
shutil.copy2(work/'quectel-CM-M',dest)
