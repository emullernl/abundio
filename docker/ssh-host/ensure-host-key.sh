#!/bin/sh
set -eu

key=/var/lib/ssh/ssh_host_ed25519_key
install -d -o root -g root -m 0700 /var/lib/ssh

if [ ! -s "$key" ] || [ ! -s "$key.pub" ]; then
	rm -f "$key" "$key.pub"
	ssh-keygen -q -t ed25519 -N "" -f "$key"
fi

chown root:root "$key" "$key.pub"
chmod 0600 "$key"
chmod 0644 "$key.pub"
