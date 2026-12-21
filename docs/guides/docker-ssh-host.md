# Use a Docker container as an Abundio SSH Host

This guide connects Abundio's existing SSH Host feature to a Linux container.
Abundio treats it like any other SSH machine; no Docker integration in Abundio
is needed.

The example files are in [`docker/ssh-host`](../../docker/ssh-host). The
container runs `systemd` for the Abundio server and keeps the `abundio` user's
home in a persistent Docker volume. SSH listens on `127.0.0.1:2222` by default.

> **Security:** this example uses `privileged: true` so `systemd` can run
> inside the container. It uses a private cgroup namespace and does not mount
> the host's cgroup tree, but privileged mode still grants broad access to the
> Docker host. This is not a strong security boundary. Only use it on a
> computer you control, do not run untrusted code in it, and do not expose the
> SSH port directly to the public internet.

## Requirements

- Docker Engine or Docker Desktop with Linux containers and Docker Compose v2.
- An SSH client (`ssh` and `ssh-keygen`).
- An Abundio version with **Settings ▸ Hosts**.

The Compose file uses a private cgroup namespace. On Linux, the Docker host
must support cgroup v2 and run Docker Compose v2.15 or later, which supports
`cgroup: private`.

## 1. Create a dedicated SSH key

Use a separate key for this container. Only the `.pub` file is made available
to the container; keep the private key on your computer.

macOS / Linux:

```sh
ssh-keygen -t ed25519 -f ~/.ssh/abundio_docker -C abundio-docker
```

PowerShell:

```powershell
ssh-keygen -t ed25519 -f "$HOME\.ssh\abundio_docker" -C abundio-docker
```

Choose whether to protect the private key with a passphrase.

## 2. Build and start the container

Run these commands from the repository root, where this guide and
`docker/ssh-host/compose.yaml` are located.

macOS / Linux:

```sh
cp docker/ssh-host/.env.example docker/ssh-host/.env
```

PowerShell:

```powershell
Copy-Item docker/ssh-host/.env.example docker/ssh-host/.env
```

Edit `docker/ssh-host/.env` and set `SSH_AUTHORIZED_KEYS` to the absolute path
of `abundio_docker.pub`. On Windows, use forward slashes, for example
`C:/Users/name/.ssh/abundio_docker.pub`; quote paths that contain spaces. Git
ignores this `.env` file.

To also host the Abundio browser UI in the container, set `ABUNDIO_WEB_PASSWORD`
to a strong password of at least 16 characters. Generate one with
`openssl rand -base64 32`. Leave it blank to keep the Web UI disabled. The
optional `ABUNDIO_WEB_PORT` defaults to `8080`; Compose publishes it on
`127.0.0.1` only.

To authenticate Copilot CLI with a token instead of `/login`, set
`COPILOT_GITHUB_TOKEN` in the same `.env` file. Use a fine-grained personal
access token owned by your personal GitHub account with the **Copilot
Requests** account permission. Leave it blank to sign in interactively.
Never commit the populated `.env` file or share the token. Docker administrators
can inspect container configuration, so use a dedicated token and revoke it
when no longer needed.

The token is read when the container is created. After changing it, recreate
the container for the new value to take effect:

```sh
docker compose --env-file docker/ssh-host/.env -f docker/ssh-host/compose.yaml up -d --force-recreate
```

Then start the container:

```sh
docker compose --env-file docker/ssh-host/.env -f docker/ssh-host/compose.yaml up -d --build
```

The container keeps the user's home directory (including Abundio data,
Workspaces, and Agent settings) and its SSH host key in Docker volumes.
`restart: unless-stopped` tells Docker to start the container again after a
Docker daemon or computer restart. The `systemd` user service starts the
Abundio server again inside the container.

## 3. Add an SSH alias

Add this entry to `~/.ssh/config` (on Windows: `$HOME\.ssh\config`):

```sshconfig
Host abundio-docker
    HostName 127.0.0.1
    Port 2222
    User abundio
    IdentityFile ~/.ssh/abundio_docker
    IdentitiesOnly yes
```

Check the container's host-key fingerprint:

```sh
docker compose --env-file docker/ssh-host/.env -f docker/ssh-host/compose.yaml exec host ssh-keygen -lf /var/lib/ssh/ssh_host_ed25519_key.pub
```

Test the SSH connection:

```sh
ssh abundio-docker
```

When connecting for the first time, compare the fingerprint shown by SSH with
the one from the previous command before trusting the host key. Abundio uses
the same SSH alias and may also ask you to confirm a new host key.

## 4. Connect from Abundio

1. Open **Settings ▸ Hosts** and select **Add a Host**.
2. Select **SSH machine** and enter `abundio-docker` as the destination.
3. Click **Add and check**. Follow the checklist and use **Install** and
   **Start** to set up the Abundio server in the container.
4. Open **File ▸ Open Remote Profile…** to open or create a Profile on this
   Host.

The image includes GitHub Copilot CLI (`copilot`), Node.js, and Git; other
Agent CLIs and project folders are not included. If
`COPILOT_GITHUB_TOKEN` is configured, login shells export it for Copilot CLI.
Otherwise, open a terminal on the Host, run `copilot`, enter `/login`, and
follow the instructions. Complete any browser sign-in on your desktop if
prompted.

After rebuilding the image, recreate the container so it uses the new image:

```sh
docker compose --env-file docker/ssh-host/.env -f docker/ssh-host/compose.yaml up -d --build --force-recreate
```

In Abundio, open **Settings ▸ Hosts** and click **Check** for this Host. It
should detect the `copilot` command; enable GitHub Copilot CLI in the Host's
Agent settings if it is not already enabled. Workspaces and Agent sessions
stay in the container's persistent home volume, not on your computer's local
disk.

### Open Abundio in a browser

After setting `ABUNDIO_WEB_PASSWORD`, recreating the container and installing
or updating the Abundio server from the desktop app, open
`http://127.0.0.1:8080` on the Docker host and sign in with that password. The
browser UI connects to the same Host Profiles, Workspaces, PTYs and Agents as
the desktop app. The web gateway starts with the Abundio server; it is not
available until that server has been installed and started.

The browser UI does not provide desktop-only features such as native file
dialogs, launching local IDEs, OS notifications, native File windows or app
updates. Use the desktop app for those actions.

The port is deliberately bound to loopback. Do not publish it on a public
interface: the Web UI can control terminals and run commands on the Host. To
use it from another computer, create an SSH tunnel to the machine running
Docker (use that machine's SSH destination, not the container's
`abundio-docker` alias):

```sh
ssh -N -L 8080:127.0.0.1:8080 <docker-host>
```

Then open `http://127.0.0.1:8080` on that computer. If you changed
`ABUNDIO_WEB_PORT`, use that value as the remote port in the tunnel command.
Changing `ABUNDIO_WEB_PASSWORD` or `ABUNDIO_WEB_PORT` requires recreating the
container. The Web UI is disabled when the password is blank.

## Manage the container and its data

Start a previously stopped container:

```sh
docker compose --env-file docker/ssh-host/.env -f docker/ssh-host/compose.yaml up -d
```

Stop and remove only the container:

```sh
docker compose --env-file docker/ssh-host/.env -f docker/ssh-host/compose.yaml down
```

The volumes are kept. Do **not** use `down -v` unless you also want to delete
Profiles, Workspaces, Agent settings, and the SSH host key.

If you change or replace `abundio_docker.pub`, recreate the container so its
entrypoint can copy the new key into SSH's authorized-keys file and refresh the
read-only file mount:

```sh
docker compose --env-file docker/ssh-host/.env -f docker/ssh-host/compose.yaml up -d --force-recreate
```

The port is only reachable from the Docker host by default. To connect from
another computer, use a VPN or SSH tunnel and restrict access with a firewall;
do not bind the port to a public network interface without additional
protection.
