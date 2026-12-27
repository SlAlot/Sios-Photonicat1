#include <assert.h>
#include "QMIThread.c"
FILE *logfilefp;
const char *get_time(void){return "test";}
pthread_mutex_t cm_command_mutex=PTHREAD_MUTEX_INITIALIZER;
static char last[256];
FILE *__wrap_fopen(const char *name,const char *mode){
    assert(strstr(name,"/var/run/qmodem/test_dir/sios-qos."));
    return fmemopen(last,sizeof(last),"w");
}
int __wrap_rename(const char *from,const char *to){return 0;}
int __wrap_unlink(const char *path){if(!strcmp(path,"/var/run/qmodem/test_dir/sios-qos"))last[0]=0;return 0;}
int main(){
    setenv("SIOS_QOS_SLOT","test",1);
    setenv("SIOS_QOS_GEN","11-22",1);
    PROFILE_T p={0};
    requestRegisterQos(&p);
    unsigned char pending[32]={1,31,0,0,QMUX_TYPE_WDS};
    s_pRequest=(PQCQMIMSG)pending;
    qos.op=QUERY;qos.txn=12;qos.bound=1;qos.sent=qos_now();
    typedef QMI_QOS_GET_QOS_INFO_TLV_GRANTED_FLOW Grant;
    unsigned char reply[20+sizeof(Grant)+7]={1,sizeof(reply)-1,0,128,4,12,2,12,0,0x33,0,sizeof(reply)-13,0,2,4,0,0,0,0,0,0x11,sizeof(Grant)-3,0,0,0xc0};
    reply[20+offsetof(Grant,ip_flow_lte_qci)]=7;
    memcpy(reply+20+sizeof(Grant),(unsigned char[]){0x16,4,0,9,0,0,0},7);
    qos_receive((PQCQMIMSG)reply);
    assert(strstr(last,"v2 11-22 ")==last && strstr(last," 7 9\n") && !qos.op);
    assert(s_pRequest==(PQCQMIMSG)pending && !s_pResponse);
    // Synthetic success result only. An unrelated transaction must not
    // invalidate the prior grant or touch a waiting WDS request.
    reply[1]=19;reply[11]=7;
    qos.op=QUERY;qos.txn=13;qos.sent=qos_now();
    qos_receive((PQCQMIMSG)reply);
    assert(qos.op==QUERY && strstr(last," 7 9\n"));
    reply[7]=13;
    qos_receive((PQCQMIMSG)reply);
    assert(!qos.op && strstr(last,"state 11-22 ")==last && strstr(last," qmiEmpty\n"));
    qos.op=QUERY;reply[14]=5;
    qos_receive((PQCQMIMSG)reply);
    assert(strstr(last," qmiUnparsed\n"));
    qos.op=QUERY;reply[14]=4;reply[16]=1;reply[18]=3;
    qos_receive((PQCQMIMSG)reply);
    assert(strstr(last," qmiError\n"));
    qos.op=QUERY;qos.sent=qos_now()-6;
    qos_receive((PQCQMIMSG)reply);
    assert(strstr(last," qmiTimeout\n"));
    assert(s_pRequest==(PQCQMIMSG)pending && !s_pResponse);
    requestRegisterQos(NULL);
    assert(!*last);
    puts("PASS primary QMI reply, WDS pending untouched, v2 session roundtrip, disconnect invalidation");
}
