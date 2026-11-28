FROM node:22-bookworm-slim

ENV container=docker

STOPSIGNAL SIGRTMIN+3

RUN apt-get update \
	&& DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
		bash \
		ca-certificates \
		curl \
		dbus \
		dbus-user-session \
		git \
		gzip \
		openssh-server \
		procps \
		systemd \
		systemd-sysv \
		util-linux \
	&& rm -rf /var/lib/apt/lists/* \
	&& useradd --create-home --shell /bin/bash abundio \
	&& install -d -m 0755 \
		/etc/ssh/authorized_keys \
		/etc/systemd/system/ssh.service.d \
		/var/lib/ssh \
		/var/lib/systemd/linger \
	&& touch /var/lib/systemd/linger/abundio \
	&& rm -f /etc/ssh/ssh_host_* \
	&& printf '%s\n' \
		'HostKey /var/lib/ssh/ssh_host_ed25519_key' \
		'AuthorizedKeysFile /etc/ssh/authorized_keys/abundio' \
		'UsePAM yes' \
		'PermitRootLogin no' \
		'PubkeyAuthentication yes' \
		'AuthenticationMethods publickey' \
		'PasswordAuthentication no' \
		'PermitEmptyPasswords no' \
		'KbdInteractiveAuthentication no' \
		'AllowUsers abundio' \
		> /etc/ssh/sshd_config.d/abundio.conf \
	&& printf '%s\n' \
		'[Service]' \
		'ExecStartPre=' \
		'ExecStartPre=/usr/local/sbin/ensure-host-key' \
		'ExecStartPre=/usr/sbin/sshd -t' \
		> /etc/systemd/system/ssh.service.d/host-key.conf \
	&& systemctl enable ssh

COPY ensure-host-key.sh /usr/local/sbin/ensure-host-key
COPY container-entrypoint.sh /usr/local/sbin/container-entrypoint

RUN chmod 0755 \
	/usr/local/sbin/ensure-host-key \
	/usr/local/sbin/container-entrypoint

ENTRYPOINT ["/usr/local/sbin/container-entrypoint"]
CMD ["/sbin/init"]
