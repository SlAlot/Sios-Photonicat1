// Read driver-active features only. No SIOCETHTOOL setters or USB enumeration.
#include <linux/ethtool.h>
#include <linux/sockios.h>
#include <net/if.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int feature(struct ethtool_gstrings *names, struct ethtool_gfeatures *bits, const char *name) {
    for (unsigned i=0; i<names->len && i/32<bits->size; ++i)
        if (!strncmp((char*)names->data+i*ETH_GSTRING_LEN,name,ETH_GSTRING_LEN))
            return !!(bits->features[i/32].active & (1u<<(i%32)));
    return -1;
}
static const char *state(int bit) {
    return bit<0 ? "null" : bit ? "true" : "false";
}
static int read_port(int fd, const char *name, int comma) {
    struct ifreq req={0};
    if (strlen(name)>=IFNAMSIZ) return 0;
    strcpy(req.ifr_name,name);
    struct ethtool_sset_info *info=calloc(1,sizeof(*info)+sizeof(unsigned));
    if (!info) return 0;
    info->cmd=ETHTOOL_GSSET_INFO;
    info->sset_mask=1ULL<<ETH_SS_FEATURES;
    req.ifr_data=(void*)info;
    unsigned n=ioctl(fd,SIOCETHTOOL,&req)==0 && info->sset_mask ? info->data[0] : 0;
    free(info);
    if (!n || n>1024) return 0;
    unsigned blocks=(n+31)/32;
    struct ethtool_gstrings *names=calloc(1,sizeof(*names)+n*ETH_GSTRING_LEN);
    struct ethtool_gfeatures *bits=calloc(1,sizeof(*bits)+blocks*sizeof(bits->features[0]));
    int ok=0;
    if (!names || !bits) goto done;
    names->cmd=ETHTOOL_GSTRINGS;
    names->string_set=ETH_SS_FEATURES;
    names->len=n;
    req.ifr_data=(void*)names;
    if (ioctl(fd,SIOCETHTOOL,&req) || names->len!=n) goto done;
    bits->cmd=ETHTOOL_GFEATURES;
    bits->size=blocks;
    req.ifr_data=(void*)bits;
    if (ioctl(fd,SIOCETHTOOL,&req) || bits->size!=blocks) goto done;
    printf("%s{\"port\":\"%s\",\"rx\":%s,\"tx4\":%s,\"tx6\":%s,\"tso\":%s,\"tso6\":%s}",
        comma?",":"",name,state(feature(names,bits,"rx-checksum")),
        state(feature(names,bits,"tx-checksum-ipv4")),state(feature(names,bits,"tx-checksum-ipv6")),
        state(feature(names,bits,"tx-tcp-segmentation")),state(feature(names,bits,"tx-tcp6-segmentation")));
    ok=1;
done:
    free(names); free(bits); return ok;
}
int main(void) {
    int fd=socket(AF_INET,SOCK_DGRAM|SOCK_CLOEXEC,0);
    struct if_nameindex *all=if_nameindex();
    if (fd<0 || !all) return 1;
    int comma=0;
    putchar('[');
    for (struct if_nameindex *p=all;p->if_index;p++) {
        char path[128],compat[128]={0};
        const char *name=p->if_name;
        if (strspn(name,"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-")!=strlen(name)) continue;
        snprintf(path,sizeof(path),"/sys/class/net/%s/device/of_node/compatible",name);
        FILE *f=fopen(path,"rb");
        if (!f) continue;
        size_t len=fread(compat,1,sizeof(compat)-1,f);
        fclose(f);
        if (len>=sizeof("rockchip,rk3568-gmac") && !strcmp(compat,"rockchip,rk3568-gmac"))
            comma |= read_port(fd,name,comma);
    }
    puts("]");
    if_freenameindex(all); close(fd);
    return 0;
}
