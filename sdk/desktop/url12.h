// HTTP(S) and a private namespace for immutable built-in help only.
// Never map an href to a RustFS pathname. An authorized local document
// can use a same-document fragment without opening another local file.
#pragma once
static inline int u12prefix(const char *s, const char *p) {
    while (*p) {
        int c=(unsigned char)*s++;
        if (c>='A' && c<='Z') c+='a'-'A';
        if (c!=*p++) return 0;
    }
    return 1;
}
static inline int u12copy(char *out,int cap,const char *s,int n) {
    if (n<0 || n>=cap) return 0;
    for (int i=0;i<n;i++) out[i]=s[i];
    out[n]=0;
    return 1;
}
static inline int url12(char *out,int cap,const char *base,const char *href) {
    if (!out || cap<1 || !href || !base) return 0;
    char a[2048], b[2048];
    int bn=0, hn=0;
    while (base[bn] && base[bn]!='#') {
        if (bn>=2047) return 0;
        bn++;
    }
    for (;href[hn];hn++)
        if (hn>=2047 || (unsigned char)href[hn]<32 || href[hn]=='\\' || href[hn]==127) return 0;
    if (*href=='#' || !*href) {
        if (!bn || bn+hn>=2048) return 0;
        u12copy(a,2048,base,bn);
        u12copy(a+bn,2048-bn,href,hn);
        return u12copy(out,cap,a,bn+hn);
    }
    int secure=u12prefix(base,"https://"), net=secure || u12prefix(base,"http://");
    int manual=u12prefix(base,"help:");
    int schemelen=u12prefix(href,"https://")?8:u12prefix(href,"http://")?7:
        u12prefix(href,"help:")?5:0;
    int pre=0;
    if (schemelen) {
        if ((schemelen==7 && secure) || (schemelen==5 && net)) return 0;
    } else {
        for (int i=0;href[i] && href[i]!='/' && href[i]!='?' && href[i]!='#';i++)
            if (href[i]==':') return 0;
        if (!manual && !net) return 0;
        int pos=manual?5:secure?8:7;
        if (href[0]=='/' && href[1]=='/') {
            if (!net) return 0;
            pre=pos-2;
        } else {
            if (net) while (pos<bn && base[pos]!='/' && base[pos]!='?') pos++;
            pre=pos;
            if (*href!='/') {
                while (pos<bn && base[pos]!='?') {
                    if (base[pos++]=='/') pre=pos;
                }
                if (*href=='?') pre=pos;
            } else if (manual) {
                href++; hn--;
            }
        }
    }
    if (!u12copy(a,2048,base,pre)) return 0;
    if (net && !schemelen && *href!='/' && *href!='?' && pre && a[pre-1]!='/') {
        if (pre>=2047) return 0;
        a[pre++]='/';
    }
    if (!u12copy(a+pre,2048-pre,href,hn)) return 0;
    int start=u12prefix(a,"https://")?8:u12prefix(a,"http://")?7:u12prefix(a,"help:")?5:0;
    if (!start) return 0;
    int i=start, n=start;
    u12copy(b,2048,start==8?"https://":start==7?"http://":"help:",start);
    if (start!=5) {
        int port=-1;
        while (a[i] && a[i]!='/' && a[i]!='?' && a[i]!='#') {
            int c=(unsigned char)a[i++];
            if (i-start>263) return 0;
            if (c>='A' && c<='Z') c+='a'-'A';
            if (port>=0) {
                if (c<'0'||c>'9'||(port=port*10+c-'0')>65535) return 0;
            } else if (c==':' && n>start) port=0;
            else if (!(c>='a'&&c<='z') && !(c>='0'&&c<='9') && c!='-' && c!='.') return 0;
            b[n++]=(char)c;
        }
        if (i==start || !port) return 0;
        b[n++]='/';
        if (a[i]=='/') i++;
    }
    const int root=n;
    int suffix=0, frag=0;
    while (a[i]) {
        if (!suffix && (i==start || a[i-1]=='/') && a[i]=='.') {
            int d=a[i+1]=='.'?2:1, next=a[i+d];
            if (!next || next=='/' || next=='?' || next=='#') {
                if (d==2 && n>root) {
                    n--;
                    while (n>root && b[n-1]!='/') n--;
                }
                i+=d+(next=='/');
                continue;
            }
        }
        unsigned char c=a[i++];
        if (c=='#') frag=1;
        if (c=='?' || frag) suffix=1;
        if (c<32 || c==127 || c=='\\') return 0;
        if (!frag && (c>=128 || c==' ')) {
            const char *digits="0123456789ABCDEF";
            if (n>2044) return 0;
            b[n++]='%'; b[n++]=digits[c>>4]; b[n++]=digits[c&15];
        } else {
            if (n>=2047) return 0;
            b[n++]=(char)c;
        }
    }
    if (n>2047 || (start==5 && n==5)) return 0;
    return u12copy(out,cap,b,n);
}
