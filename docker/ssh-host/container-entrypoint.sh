#!/bin/sh
set -eu

if [ ! -f /home/abundio/.npmrc ]; then
	printf '%s\n' 'prefix=/home/abundio/.local' > /home/abundio/.npmrc
fi
chown abundio:abundio /home/abundio/.npmrc
install -d -o abundio -g abundio -m 0755 /home/abundio/.local/bin

install -d -o root -g root -m 0755 /etc/ssh/authorized_keys
tr -d '\r' < /mnt/authorized_keys.pub > /etc/ssh/authorized_keys/abundio
chown root:root /etc/ssh/authorized_keys/abundio
chmod 0644 /etc/ssh/authorized_keys/abundio

exec "$@"
