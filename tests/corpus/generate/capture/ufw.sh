# iptables rules inside the container's own network namespace; ulogd2 writes them in the kernel's LOG format (LOGEMU)
run ufw --cap-add NET_ADMIN alpine tail -f /dev/null
in_ ufw sh -s <<'S'
set -e
apk add -q --no-cache ulogd iptables
printf '[global]\nlogfile="/dev/null"\nstack=log1:NFLOG,base1:BASE,ifi1:IFINDEX,ip2str1:IP2STR,print1:PRINTPKT,emu1:LOGEMU\n[log1]\ngroup=0\n[emu1]\nfile="/logs/ufw.log"\nsync=1\n' > /etc/ulogd.conf
ulogd -d
iptables -A INPUT -p tcp --dport 23 -j NFLOG --nflog-prefix '[UFW BLOCK] '
iptables -A INPUT -p tcp --dport 23 -j DROP
iptables -A INPUT -p udp --dport 161 -j NFLOG --nflog-prefix '[UFW BLOCK] '
iptables -A INPUT -p icmp -j NFLOG --nflog-prefix '[UFW ALLOW] '
S
in_ client sh -c 'for n in $(seq 1 10); do nc -w 1 -s 10.77.2.$n ufw 23 </dev/null; echo x | nc -u -w 1 -s 10.77.2.$n ufw 161; done; ping -c 5 -I 10.77.1.6 ufw >/dev/null; true'
ver ulogd in_ ufw ulogd -V; finish ufw
