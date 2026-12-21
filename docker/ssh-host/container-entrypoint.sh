#!/bin/sh
set -eu

if [ ! -f /home/abundio/.npmrc ]; then
	printf '%s\n' 'prefix=/home/abundio/.local' > /home/abundio/.npmrc
fi
chown abundio:abundio /home/abundio/.npmrc
install -d -o abundio -g abundio -m 0755 /home/abundio/.local/bin

if [ -n "${COPILOT_GITHUB_TOKEN:-}" ] || [ -n "${ABUNDIO_WEB_PASSWORD:-}" ]; then
	install -d -o root -g abundio -m 0750 /run/abundio
fi

if [ -n "${COPILOT_GITHUB_TOKEN:-}" ]; then
	printf '%s' "$COPILOT_GITHUB_TOKEN" > /run/abundio/copilot-github-token
	chown root:abundio /run/abundio/copilot-github-token
	chmod 0640 /run/abundio/copilot-github-token
fi

web_unit_dir=/home/abundio/.config/systemd/user/abundio-server.service.d
if [ -n "${ABUNDIO_WEB_PASSWORD:-}" ]; then
	printf '%s' "$ABUNDIO_WEB_PASSWORD" > /run/abundio/web-password
	chown root:abundio /run/abundio/web-password
	chmod 0640 /run/abundio/web-password
	install -d -o abundio -g abundio -m 0755 "$web_unit_dir"
	cat > "$web_unit_dir/20-web-ui.conf" <<'EOF'
[Service]
Environment=ABUNDIO_WEB_PASSWORD_FILE=/run/abundio/web-password
Environment=ABUNDIO_WEB_ROOT=/opt/abundio/web
Environment=ABUNDIO_WEB_LISTEN=0.0.0.0:8080
EOF
	chown abundio:abundio "$web_unit_dir/20-web-ui.conf"
	chmod 0644 "$web_unit_dir/20-web-ui.conf"
else
	rm -f /run/abundio/web-password
	rm -f "$web_unit_dir/20-web-ui.conf"
fi

unset COPILOT_GITHUB_TOKEN
unset ABUNDIO_WEB_PASSWORD

install -d -o root -g root -m 0755 /etc/ssh/authorized_keys
tr -d '\r' < /mnt/authorized_keys.pub > /etc/ssh/authorized_keys/abundio
chown root:root /etc/ssh/authorized_keys/abundio
chmod 0644 /etc/ssh/authorized_keys/abundio

exec "$@"
