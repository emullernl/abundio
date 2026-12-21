# The network fence is set from outside the container and fails closed

A container reaches the internet but not the programs on its Host, except Abundio's own container listener. The firewall rules live where a process in the container cannot change them: a short-lived `--privileged --network host` helper container adds them to the Docker engine's own network namespace (the Docker Desktop, Colima or OrbStack VM, or the Linux host), and the workspace container gets no `NET_ADMIN`. The rules are applied before every container start, and if they cannot be set the container does not start.

## Considered Options

- **Fail open with a warning.** Rejected: the fence is the reason to use a container; a container that silently is not fenced breaks the promise.
- **No fence.** Rejected for the same reason.
- **`--network none` plus a proxy.** Rejected: Agents need ordinary outbound internet, and a proxy breaks every tool that ignores proxy settings.

## Consequences

- The helper needs the engine to allow privileged containers, which local Docker Desktop, Colima, OrbStack and Docker on Linux do.
- Dev servers in a container are reached through **Port forwards** carried by `abundio-server` inside the container, not through published ports, which also keeps working when the Host is remote.
- The fence is IPv4 only (iptables). Container networks are made with IPv6 off, a network found with IPv6 on is made again, and a fence is never set on one that has it: the container does not start.
- The jumps to a Workspace's chain match by source address, so the fence also drops anything that enters from the network's bridge with a source outside its subnet. Containers have `NET_RAW` dropped, but an image build's `RUN` steps keep it (ADR-0078).
- The Host is refused by what it is, not only by range: every address of the engine's own network namespace (`addrtype LOCAL`) is refused after the allowed listener, resolver and Host exceptions, in every mode. On Docker on Linux the Host's public address is one of them, and is in no private range.
- A project's own image is built behind this fence too, in a **Fenced builder** on the Workspace network (ADR-0078).
