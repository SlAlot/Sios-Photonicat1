// Construct the exact vendor WDS request in memory with a stale PDP context.
#include <assert.h>
#include "QMIThread.c"

static void check(const char *automatic, const char *manual, const char *want, int index, int family) {
    unsigned char buffer[2048] = {0};
    PQMUX_MSG msg=(PQMUX_MSG)buffer;
    PROFILE_T p={0};
    p.profile_index=1;
    p.pdp=1;
    p.curIpFamily=family;
    strcpy(p.old_apn,"3GNET");
    if(automatic) setenv("QMODEM_RM550_SESSION_APN", automatic, 1);
    else unsetenv("QMODEM_RM550_SESSION_APN");
    p.apn=(char*)manual;
    int n=WdsStartNwInterfaceReq(msg,&p)-sizeof(QMIWDS_START_NETWORK_INTERFACE_REQ_MSG);
    unsigned char *tlv=(unsigned char *)(&msg->StartNwInterfaceReq+1);
    int apns=0, indices=0, families=0;
    while(n>0){
        assert(n>=3);
        int len=tlv[1]+256*tlv[2];
        assert(n>=3+len);
        switch(*tlv){
            case 0x14: assert(want && len==(int)strlen(want) && !memcmp(tlv+3,want,len)); apns++;break;
            case 0x31: assert(len==1 && tlv[3]==1);indices++;break;
            case 0x19: assert(len==1 && tlv[3]==family);families++;break;
        }
        tlv+=3+len; n-=3+len;
    }
    assert(apns==(want!=NULL) && indices==index && families==1);
    assert(!strcmp(p.old_apn,"3GNET"));
}

FILE *logfilefp;
const char *get_time(void){return "test";}
pthread_mutex_t cm_command_mutex=PTHREAD_MUTEX_INITIALIZER;
static int sends;
static int fake_send(PQCQMIMSG msg){
    const unsigned char *b=(const unsigned char*)msg;
    assert(b[4]==QMUX_TYPE_QOS && rd16(b+9)==QUERY);
    assert(rd16(b+11)==7 && b[13]==1 && rd16(b+14)==4 && !rd32(b+16));
    sends++;
    return 0;
}
static void qos_tests(void){
    unsetenv("SIOS_QOS_SLOT");
    PROFILE_T p={0};
    char dir[]="/tmp/pc-qos-XXXXXX",path[256];
    assert(mkdtemp(dir));
    int saved=open(".",O_RDONLY);
    assert(saved>=0 && !chdir(dir));
    assert(!mkdir("class",0700) && !mkdir("class/net",0700) && !mkdir("class/usbmisc",0700));
    assert(!mkdir("class/net/test",0700) && !mkdir("class/usbmisc/cdc-wdm7",0700));
    assert(!mkdir("dev",0700));
    snprintf(path,sizeof(path),"%s/dev",dir);
    assert(!symlink(path,"class/net/test/device"));
    strcpy(p.qmichannel,"/dev/cdc-wdm7");
    strcpy(p.usbnet_adapter,"test");
    assert(!qos_request(&p,BIND,dir));
    assert(!symlink(path,"class/usbmisc/cdc-wdm7/device"));
    FILE *f=fopen("dev/bInterfaceNumber","w");
    assert(f && fputs("0a\n",f)>=0 && !fclose(f));
    PQCQMIMSG bind_msg=qos_request(&p,BIND,dir);
    unsigned char *b=(unsigned char*)bind_msg;
    assert(b && rd16(b+9)==BIND && rd16(b+11)==11 && b[13]==0x10);
    assert(rd32(b+16)==DATA_EP_TYPE_HSUSB && rd32(b+20)==10);
    assert(!p.rmnet_info.ep_type && !p.muxid);
    free(bind_msg);
    assert(!unlink("dev/bInterfaceNumber") && !unlink("class/net/test/device"));
    assert(!unlink("class/usbmisc/cdc-wdm7/device") && !rmdir("dev"));
    assert(!rmdir("class/usbmisc/cdc-wdm7") && !rmdir("class/net/test"));
    assert(!rmdir("class/usbmisc") && !rmdir("class/net") && !rmdir("class"));
    assert(!fchdir(saved) && !close(saved) && !rmdir(dir));
    p.qmap_mode=1;
    assert(!qos_request(&p,BIND,dir));
    p.rmnet_info.size=sizeof(p.rmnet_info);p.rmnet_info.ep_type=DATA_EP_TYPE_HSUSB;p.muxid=0x82;
    b=(unsigned char*)qos_request(&p,BIND,dir);
    assert(b && rd16(b+11)==15 && b[24]==0x11 && b[27]==0x82);
    free(b);
    unsigned char reply[]={1,19,0,128,4,5,2,1,0,BIND,0,7,0,2,4,0,0,0,0,0};
    requestRegisterQos(&p);
    qos.op=BIND;qos.txn=2;qos.sent=qos_now();
    qos_receive((PQCQMIMSG)reply);
    assert(!qos.bound);
    reply[7]=2;
    qos_receive((PQCQMIMSG)reply);
    assert(qos.bound);
    qmidev_send=fake_send;
    p.qos_id=123;
    assert(!requestGetQosInfo(&p) && sends==1 && p.qos_id==123);
    assert(!requestGetQosInfo(&p) && sends==1);
    qos.sent-=6;
    assert(!requestGetQosInfo(&p) && !qos.op && qos.failures==1);
    reply[9]=QUERY;reply[7]=qos.txn;
    qos_receive((PQCQMIMSG)reply);
    assert(qos.failures==1);
    qos.next=0;
    qos.subscribed=1;
    assert(!requestGetQosInfo(&p) && sends==2);
    qos.sent-=6;
    reply[7]=qos.txn;
    qos_receive((PQCQMIMSG)reply);
    assert(!qos.op && qos.failures==2);
    requestRegisterQos(NULL);
    assert(!qos.bound && !qos.connected && !requestGetQosInfo(&p) && sends==2);
    typedef QMI_QOS_GET_QOS_INFO_TLV_GRANTED_FLOW Grant;
    unsigned char raw[sizeof(Grant)+7]={0x11,sizeof(Grant)-3,0,0,0xc0};
    raw[offsetof(Grant,ip_flow_lte_qci)]=7;
    memcpy(raw+sizeof(Grant),(unsigned char[]){0x16,4,0,9,0,0,0},7);
    struct classes v={0};
    assert(!granted(raw,sizeof(raw),0,&v) && v.lte==7 && v.nr==9);
    raw[4]=0x40;
    assert(granted(raw,sizeof(raw),0,&v)<0);
    assert(!granted(raw,sizeof(Grant),0,&v) && v.lte==7 && !v.nr);
    raw[4]=0x80;
    assert(!granted(raw,sizeof(raw),0,&v) && !v.lte && v.nr==9);
    assert(granted(raw,sizeof(raw)-1,0,&v)<0);
    assert(granted((unsigned char[]){0x10,1,0,2},4,0,&v)==-2);
    puts("PASS native USB binding, QMAP, primary query without indication, late reply, backoff, disconnect, LTE/NR masks");
}

int main(void){
    qos_tests();
    unsigned id=0,state=0;
    unsigned char data[]={1,9,0,42,0,0,0,1,0,0,0,0,0x17,4,0,9,0,0,0,0x18,4,0,9,0,0,0};
    assert(class5(data,sizeof(data),1,&id,&state)==9 && id==42 && state==0);
    assert(class5(data,sizeof(data)-1,1,&id,&state)<0);
    data[22]=7;
    assert(class5(data,sizeof(data),1,&id,&state)<0);
    data[12]=0x16;
    assert(class5(data+12,7,0,NULL,NULL)==9);
    data[15]=0;
    assert(class5(data+12,7,0,NULL,NULL)<0);
    assert(class5(data,12,1,&id,&state)==0);
    for(int f=4;f<=6;f+=2) {
        check("cmnet",NULL,"cmnet",0,f);
        check("ctnet",NULL,"ctnet",0,f);
        check("cbnet",NULL,"cbnet",0,f);
        check("3gnet",NULL,"3gnet",0,f);
        check("",NULL,NULL,0,f);
        check("bad apn",NULL,NULL,0,f);
        check(NULL,NULL,NULL,1,f);
        check("cmnet","private.example","private.example",1,f);
    }
    puts("PASS 16 QMI WDS message cases");
    return 0;
}
