#!/bin/sh
set -eu

install -d -o root -g root -m 0755 /etc/ssh/authorized_keys
tr -d '\r' < /mnt/authorized_keys.pub > /etc/ssh/authorized_keys/abundio
chown root:root /etc/ssh/authorized_keys/abundio
chmod 0644 /etc/ssh/authorized_keys/abundio

exec "$@"
