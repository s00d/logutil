# The classic daemons of a Linux server, logging through rsyslog. The other side is our own client container.
run unix alpine tail -f /dev/null
in_ unix sh -s <<'S'
set -e
apk add -q --no-cache rsyslog openssh cronie postfix dovecot fail2ban bind dnsmasq logger
rsyslogd -f /gen/conf/rsyslog-unix.conf
adduser -D alice; echo 'alice:corpus' | chpasswd
ssh-keygen -A >/dev/null; echo 'LogLevel VERBOSE' >> /etc/ssh/sshd_config; /usr/sbin/sshd
echo '* * * * * /bin/true' | crontab -; crond
postconf -e 'mydestination=shop.example,localhost' 'myhostname=mail.shop.example' 'mynetworks=127.0.0.0/8' 'maillog_file='; newaliases; postfix start
cp /gen/conf/dovecot.conf /etc/dovecot/dovecot.conf; dovecot
rm -f /etc/fail2ban/jail.d/*; cp /gen/conf/jail.local /etc/fail2ban/; printf '[Definition]\nlogtarget = /logs/fail2ban.log\n' > /etc/fail2ban/fail2ban.local; fail2ban-client start
named -c /gen/conf/named.conf
dnsmasq --port=5354 --log-queries=extra --log-facility=/logs/dnsmasq.log --address=/shop.example/10.77.200.6 --no-resolv --user=root
S
in_ client sh -s < "$here/conf/unix-visitors"
in_ unix sh -s <<'S'
printf 'Subject: bounce\n\nhi\n' | sendmail nobody-here@shop.example
for n in $(seq 1 30); do logger -t shop -p user.info "order $n created"; done; logger -t shop -p user.err -i "charge failed: payment declined"
for n in $(seq 1 30); do logger --rfc5424 -n 127.0.0.1 -P 514 -d -t shop --msgid ORDER --sd-id shop@32473 --sd-param "order=\"$n\"" --sd-param 'customer="café \"x\""' "order $n created"; done
timeout 90 tail -n +1 -f /logs/syslog.log | grep -m1 CMD
true
S
ver openssh in_ unix ssh -V; ver postfix in_ unix postconf mail_version; ver dovecot in_ unix dovecot --version; ver fail2ban in_ unix fail2ban-client --version; ver bind in_ unix named -v; ver dnsmasq in_ unix dnsmasq --version; ver cronie in_ unix crond -V
finish unix
