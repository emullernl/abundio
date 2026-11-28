# Een Docker-container als SSH-host voor Abundio

Deze handleiding laat de bestaande SSH-integratie van Abundio verbinden met
een Linux-container op dezelfde computer. Abundio ziet de container als een
gewone SSH-host; hiervoor is geen Docker-integratie in Abundio nodig.

De voorbeeldbestanden staan in [`docker/ssh-host`](../../docker/ssh-host).
De container gebruikt `systemd` voor de Abundio-server en heeft een persistent
volume voor de gebruiker `abundio`. SSH luistert alleen op `127.0.0.1:2222`.

> **Beveiliging:** deze voorbeeldcontainer gebruikt `privileged: true` en
> toegang tot de cgroups om `systemd` te laten draaien. Dat geeft de container
> ruime rechten op de Docker-host en is geen sterke beveiligingsgrens. Gebruik
> dit alleen op een computer die je beheert, voer er geen niet-vertrouwde code
> in uit en stel de SSH-poort niet rechtstreeks bloot aan het internet.

## Benodigd

- Docker Engine of Docker Desktop met Linux-containers en Docker Compose v2.
- Een SSH-client (`ssh` en `ssh-keygen`).
- Een Abundio-versie met **Settings ▸ Hosts**.

## 1. Maak een aparte SSH-sleutel

Gebruik voor deze container bij voorkeur een aparte sleutel. Deel alleen het
`.pub`-bestand met de container; de privésleutel blijft op je computer.

macOS / Linux:

```sh
ssh-keygen -t ed25519 -f ~/.ssh/abundio_docker -C abundio-docker
```

PowerShell:

```powershell
ssh-keygen -t ed25519 -f "$HOME\.ssh\abundio_docker" -C abundio-docker
```

Kies zelf of je de privésleutel met een wachtwoordzin beveiligt.

## 2. Bouw en start de container

Voer de opdracht uit vanuit de hoofdmap van de repository waarin deze
handleiding en `docker/ssh-host/compose.yaml` staan.

macOS / Linux:

```sh
cp docker/ssh-host/.env.example docker/ssh-host/.env
```

PowerShell:

```powershell
Copy-Item docker/ssh-host/.env.example docker/ssh-host/.env
```

Pas in `docker/ssh-host/.env` de waarde van `SSH_AUTHORIZED_KEYS` aan naar het
absolute pad van `abundio_docker.pub`. Gebruik op Windows forward slashes, zoals
`C:/Users/naam/.ssh/abundio_docker.pub`; zet paden met spaties tussen
aanhalingstekens. Het `.env`-bestand wordt niet door Git opgenomen.

Start daarna de container:

```sh
docker compose --env-file docker/ssh-host/.env \
  -f docker/ssh-host/compose.yaml up -d --build
```

De configuratie bewaart de Home-directory (waaronder Abundio-data,
Workspaces en Agent-instellingen) en de SSH-hostsleutel in Docker-volumes.
`restart: unless-stopped` laat Docker de container na een Docker-daemon- of
computerherstart weer starten. De `systemd`-user service van Abundio start dan
de server opnieuw.

## 3. Voeg een SSH-alias toe

Voeg dit toe aan `~/.ssh/config` (Windows: `$HOME\.ssh\config`):

```sshconfig
Host abundio-docker
    HostName 127.0.0.1
    Port 2222
    User abundio
    IdentityFile ~/.ssh/abundio_docker
    IdentitiesOnly yes
```

Controleer de host-fingerprint eerst in de container:

```sh
docker compose --env-file docker/ssh-host/.env \
  -f docker/ssh-host/compose.yaml exec host \
  ssh-keygen -lf /var/lib/ssh/ssh_host_ed25519_key.pub
```

Test daarna de verbinding:

```sh
ssh abundio-docker
```

Vergelijk bij de eerste verbinding de getoonde fingerprint met die uit de
vorige opdracht voordat je de host key vertrouwt. Abundio gebruikt dezelfde
SSH-alias en toont zo nodig zelf ook een bevestiging voor een nieuwe host key.

## 4. Koppel de Host in Abundio

1. Open **Settings ▸ Hosts** en kies **Add a Host**.
2. Selecteer **SSH machine** en vul `abundio-docker` in als bestemming.
3. Klik **Add and check**. Doorloop daarna de checklist en gebruik **Install**
   en **Start** om de Abundio-server op de container in te stellen.
4. Open **File ▸ Open Remote Profile…** om een Profile op deze Host te openen
   of aan te maken.

Installeer gewenste Agent-CLI's als gebruiker `abundio` en meld je daarbij aan
via een terminal op de Host. De container bevat Node.js en Git, maar geen
Agent-CLI's of projectmappen. Workspaces en Agent-sessies leven in het
persistente Home-volume van de container, niet op de lokale schijf van je
computer.

## Beheren en gegevens bewaren

Start een eerder gestopte container opnieuw met:

```sh
docker compose --env-file docker/ssh-host/.env \
  -f docker/ssh-host/compose.yaml up -d
```

Stop en verwijder alleen de container met:

```sh
docker compose --env-file docker/ssh-host/.env \
  -f docker/ssh-host/compose.yaml down
```

De volumes blijven dan behouden. **Gebruik `down -v` niet**, tenzij je ook de
Profiles, Workspaces, Agent-instellingen en SSH-hostsleutel wilt verwijderen.
Als je de host key-volume verwijdert, verandert de fingerprint en vraagt SSH
opnieuw om bevestiging.

De poort is standaard alleen lokaal bereikbaar. Voor toegang vanaf een andere
computer gebruik je een beveiligde VPN of SSH-tunnel; bind de poort niet
zonder aanvullende toegangsbeveiliging aan een publiek netwerkadres.
