// Quectel QCQMUX.h: global flow indication 0x31 and granted QoS 0x33.
// A flow identifier is never a 5QI. Only accept explicit 5G class TLVs.
#include <time.h>
#include <unistd.h>
static unsigned rd16(const unsigned char *s){return s[0]+256u*s[1];}
static unsigned rd32(const unsigned char *s){return rd16(s)+(rd16(s+2)<<16);}
static int class5(const unsigned char *p,size_t n,int indication,unsigned *id,unsigned *state){
    unsigned qi=0,seen=0,tag=indication?0x17:0x16;
    while(n){
        if(n<3)return -1;
        unsigned t=p[0],len=rd16(p+1);
        p+=3;n-=3;
        if(len>n)return -1;
        if(indication && t==1){
            if(len!=9 || seen++)return -1;
            *id=rd32(p);*state=rd32(p+5);
        }
        if(t==tag || t==tag+1){
            if(len!=4)return -1;
            unsigned value=rd32(p);
            if(!value || value>254 || (qi && value!=qi))return -1;
            qi=value;
        }
        p+=len;n-=len;
    }
    return indication && !seen ? -1 : (int)qi;
}
static long qos_now(void){
    struct timespec t;
    return clock_gettime(CLOCK_BOOTTIME,&t)?0:t.tv_sec;
}
static void qos_publish(unsigned lte,unsigned nr,const char *state){
    const char *slot=getenv("SIOS_QOS_SLOT"), *gen=getenv("SIOS_QOS_GEN");
    char path[180],tmp[220];
    if(!slot || !*slot || strlen(slot)>64 || strspn(slot,"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-")!=strlen(slot)
       || !gen || !*gen || strlen(gen)>32 || strspn(gen,"0123456789-")!=strlen(gen))return;
    snprintf(path,sizeof(path),"/var/run/qmodem/%s_dir/sios-qos",slot);
    if(!lte && !nr && !state){unlink(path);return;}
    snprintf(tmp,sizeof(tmp),"%s.%d",path,getpid());
    FILE *fp=fopen(tmp,"wx");
    if(!fp)return;
    int ok=state ? fprintf(fp,"state %s %d %ld %s\n",gen,getpid(),qos_now(),state)>0 :
        fprintf(fp,"v2 %s %d %ld %u %u\n",gen,getpid(),qos_now(),lte,nr)>0;
    if(fclose(fp)==0 && ok)rename(tmp,path);
    unlink(tmp);
}

#include <stddef.h>
#include <sys/stat.h>
// Qualcomm QoS v01, not the older UMTS flow mask. Check each direction
// separately before accepting either the embedded QCI or the extra 5QI TLV.
struct classes { unsigned lte,nr; };
static int granted(const unsigned char *p,size_t n,int ind,struct classes *out){
    unsigned id=0,state=0,mask[2]={0},seen=0,first=ind?0x10:0x11;
    unsigned nr_tag=ind?0x17:0x16, nr_seen=0;
    int nr=class5(p,n,ind,&id,&state);
    if(nr<0 || (ind && id))return -1;
    if(ind && state!=QOS_IND_FLOW_STATE_ACTIVATED && state!=QOS_IND_FLOW_STATE_MODIFIED &&
       state!=QOS_IND_FLOW_STATE_ENABLED)return -2;
    unsigned lte=0;
    // class5 already validated every TLV boundary.
    while(n){
        unsigned t=p[0],len=rd16(p+1);
        p+=3;n-=3;
        if(!ind && t==0x10){
            if(len!=1)return -1;
            if(p[0]!=1)return -2;
        }
        if(t==first || t==first+1){
            unsigned dir=t-first;
            typedef QMI_QOS_GET_QOS_INFO_TLV_GRANTED_FLOW Grant;
            if((seen & (1u<<dir)) || len!=sizeof(Grant)-3)return -1;
            seen|=1u<<dir;
            mask[dir]=rd16(p);
            if(mask[dir]&0x4000){
                unsigned v=rd32(p+offsetof(Grant,ip_flow_lte_qci)-3);
                if(!v || v>254 || (lte && v!=lte))return -1;
                lte=v;
            }
        }
        if(t==nr_tag || t==nr_tag+1){
            unsigned bit=1u<<(t-nr_tag);
            if(nr_seen&bit)return -1;
            nr_seen|=bit;
        }
        p+=len;n-=len;
    }
    for(unsigned i=0;i<2;i++)
        if((nr_seen&(1u<<i)) && !(mask[i]&0x8000))return -1;
    *out=(struct classes){lte,(unsigned)nr};
    return 0;
}

// The stock qmi_wwan has no vendor RMNET ioctl. Resolve the control
// and data devices independently, never assume a USB interface number.
static int endpoint(PROFILE_T *p,const char *sys){
    if(p->proxy[0])return -1;
    if(p->qmap_mode)return p->rmnet_info.size && p->rmnet_info.ep_type && p->muxid ? 0:-1;
    const char *ctl=strrchr(p->qmichannel,'/');
    if(!ctl || strncmp(++ctl,"cdc-wdm",7) || strchr(p->usbnet_adapter,'/'))return -1;
    char net[512],control[512],path[560];
    struct stat a,b;
    snprintf(net,sizeof(net),"%s/class/net/%s/device",sys,p->usbnet_adapter);
    snprintf(control,sizeof(control),"%s/class/usbmisc/%s/device",sys,ctl);
    if(stat(net,&a) || stat(control,&b) || a.st_dev!=b.st_dev || a.st_ino!=b.st_ino)return -1;
    snprintf(path,sizeof(path),"%s/bInterfaceNumber",net);
    FILE *f=fopen(path,"r");
    if(!f)return -1;
    unsigned iface=0;
    char extra;
    int ok=fscanf(f,"%x %c",&iface,&extra)==1 && iface<=255;
    fclose(f);
    if(!ok)return -1;
    p->rmnet_info.ep_type=DATA_EP_TYPE_HSUSB;
    p->rmnet_info.iface_id=iface;
    return 0;
}

enum { BIND=QMI_QOS_BIND_DATA_PORT_REQ, QUERY=QMI_QOS_GET_QOS_INFO_REQ,
       SUBSCRIBE=QMI_QOS_INDICATION_REGISTER_REQ };
static struct {
    unsigned connected,op,txn,bound,queried,subscribed,failures;
    long sent,next;
} qos;
static int result_code(const unsigned char *p,size_t n){
    int result=-1;
    while(n){
        if(n<3)return -1;
        unsigned t=p[0],len=rd16(p+1);
        p+=3;n-=3;
        if(len>n)return -1;
        if(t==2){
            if(len!=4 || result!=-1)return -1;
            result=rd16(p)?(rd16(p+2)?(int)rd16(p+2):-1):(rd16(p+2)?-1:0);
        }
        p+=len;n-=len;
    }
    return result;
}
static void qos_failure(unsigned op,int code){
    if(op==SUBSCRIBE)qos.subscribed=2;
    else qos_publish(0,0,op==BIND?"qmiUnbound":code==-ETIMEDOUT?"qmiTimeout":
                     code==-EBADMSG?"qmiUnparsed":"qmiError");
    if(!qos.failures || qos.failures==3)
        dbg_time("Sios QoS op=0x%02x error=%d",op,code);
    qos.failures++;
    qos.next=qos_now()+(qos.failures>=3?300:30);
    qos.op=0;
}
// Called with cm_command_mutex held. These replies never enter the
// synchronous WDS request/response slot.
static void qos_receive(PQCQMIMSG msg){
    const unsigned char *b=(const unsigned char *)msg;
    size_t n=rd16(b+1)+1;
    if(!qos.connected || n<13 || rd16(b+11)!=n-13)return;
    unsigned op=rd16(b+9);
    int ind=b[6]==4 && op==QMI_QOS_GLOBAL_QOS_FLOW_IND;
    if(ind){
        unsigned id=0,state=0;
        if(qos.subscribed!=1 || class5(b+13,n-13,1,&id,&state)<0 || id)return;
    }else{
        if(b[6]!=2 || !qos.op || op!=qos.op || rd16(b+7)!=qos.txn)return;
        if(qos_now()-qos.sent>=5){qos_failure(op,-ETIMEDOUT);return;}
        qos.op=0;
        int err=result_code(b+13,n-13);
        if(op==SUBSCRIBE)qos.subscribed=err?2:1;
        if(err){qos_failure(op,err<0?-EBADMSG:err);return;}
        if(op==BIND){qos.bound=1;qos.next=0;dbg_time("Sios QoS bind OK");return;}
        if(op==SUBSCRIBE)return;
        qos.failures=0;
    }
    struct classes v={0};
    int rc=granted(b+13,n-13,ind,&v);
    static int last=-100;
    int status=rc?rc:(v.nr?2:0)+(v.lte?1:0);
    if(status!=last){
        dbg_time("Sios QoS primary status=%d",status);
        last=status;
    }
    if(!ind)qos.next=qos_now()+30;
    if(!rc && (v.lte || v.nr))qos_publish(v.lte,v.nr,NULL);
    else if(!ind || rc==-2)
        qos_publish(0,0,rc==-2?"qmiInactive":rc?"qmiUnparsed":"qmiEmpty");
}
static int requestRegisterQos(PROFILE_T *profile){
    pthread_mutex_lock(&cm_command_mutex);
    memset(&qos,0,sizeof(qos));
    qos.connected=profile!=NULL;
    qos_publish(0,0,NULL);
    pthread_mutex_unlock(&cm_command_mutex);
    return 0;
}
static PQCQMIMSG qos_request(PROFILE_T *profile,unsigned op,const char *sys){
    PROFILE_T copy=*profile;
    if(op==BIND){
        if(endpoint(&copy,sys))return NULL;
        return ComposeQMUXMsg(QMUX_TYPE_QOS,BIND,QosSetBindMuxDataPort,&copy);
    }
    if(op==SUBSCRIBE)return ComposeQMUXMsg(QMUX_TYPE_QOS,SUBSCRIBE,QosIndRegReq,NULL);
    copy.qos_id=0; // NETMGR_QMI_PRIMARY_FLOW_ID, independent of PDP CID and QFI
    return ComposeQMUXMsg(QMUX_TYPE_QOS,QUERY,QosGetQosInfoReq,&copy);
}
static int requestGetQosInfo(PROFILE_T *profile){
    long now=qos_now();
    if(!now || pthread_mutex_trylock(&cm_command_mutex))return 0;
    if(qos.op && now-qos.sent>=5)qos_failure(qos.op,-ETIMEDOUT);
    if(qos.connected && !qos.op && now>=qos.next){
        unsigned op=!qos.bound?BIND:(!qos.subscribed && qos.queried?SUBSCRIBE:QUERY);
        PQCQMIMSG req=qos_request(profile,op,"/sys");
        if(req){
            qos.txn=rd16((unsigned char *)req+7);
            if(op==QUERY)qos.queried=1;
            qos.sent=now;
            qos.op=op;
            int err=qmidev_send(req);
            if(err)qos_failure(op,err);
            free(req);
        }else qos_failure(op,-ENODEV);
    }
    pthread_mutex_unlock(&cm_command_mutex);
    return 0;
}
