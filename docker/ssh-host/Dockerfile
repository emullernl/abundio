FROM node:22-bookworm-slim AS web-build

WORKDIR /workspace
RUN corepack enable
COPY package.json pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY . .
ENV VITE_ABUNDIO_WEB=true
RUN pnpm build

FROM node:22-bookworm-slim

ENV container=docker

STOPSIGNAL SIGRTMIN+3
EXPOSE 22 8080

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
	&& install -d -o abundio -g abundio -m 0755 /home/abundio/.local/bin \
	&& printf '%s\n' 'prefix=/home/abundio/.local' > /home/abundio/.npmrc \
	&& chown abundio:abundio /home/abundio/.npmrc \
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

# Install the official CLI system-wide so the SSH user's login shell can find it.
RUN npm_config_ignore_scripts=false npm install --global @github/copilot \
	&& copilot --version

COPY --from=web-build /workspace/dist /opt/abundio/web
COPY docker/ssh-host/ensure-host-key.sh /usr/local/sbin/ensure-host-key
COPY docker/ssh-host/container-entrypoint.sh /usr/local/sbin/container-entrypoint
COPY docker/ssh-host/abundio-profile.sh /etc/profile.d/abundio-local-bin.sh

RUN chmod 0755 \
	/usr/local/sbin/ensure-host-key \
	/usr/local/sbin/container-entrypoint \
	/etc/profile.d/abundio-local-bin.sh

ENTRYPOINT ["/usr/local/sbin/container-entrypoint"]
CMD ["/sbin/init"]
