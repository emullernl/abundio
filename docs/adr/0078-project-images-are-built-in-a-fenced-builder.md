# Project images are built in a fenced builder

Building a Container workspace's image runs the project's code: the `RUN` and `ADD <url>` steps of its own Dockerfile, and the shell and installers of the Agent layer on top of any image the project names. Those steps used to run on the Docker builder's own network, outside the **Network fence** (ADR-0074), where they could reach the Host's local services, the local network, and every site the **Container firewall** refuses. So every build from a project's image now runs in a **Fenced builder**: the Workspace's own BuildKit container, attached to the Workspace's network with the network's gateway as its nameserver. The network and its fence are made first, so the build's steps get the same fence and firewall as the container, and the sites a build is refused are listed among the **Blocked sites**. The builder is kept between builds for its layer cache, stopped when a build ends, and removed with the Workspace and on Reset container. A project Dockerfile and its Agent layer are built together (a bake with a named context), because a builder of its own does not see the engine's images. Abundio's own Default image, and the Agent layer on it, are built as before: they run no project code.

Without buildx, or when the builder cannot be made, the build falls back to Docker's classic builder with `--network` the Workspace network (`DOCKER_BUILDKIT=0`); only if that fails too does the build fail.

## Considered Options

- **Warn, or ask before building.** Rejected: a project Dockerfile is exactly the untrusted code a container is for.
- **Fence only the project's Dockerfile.** Rejected: the Agent layer on a project's image runs that image's `sh`, `apt` and `npm`, which the project controls.
- **A builder per build.** Rejected: every build would start without a cache.
- **One builder for all Workspaces.** Rejected: it would need a network and rules of its own, apart from each Workspace's firewall.
- **Rootless BuildKit.** Rejected: it needs unprivileged user namespaces, which Colima's VM (Ubuntu's AppArmor rule) refuses.
- **Fence only, not the firewall.** Rejected: a build could then fetch from sites the container itself may not reach.

## Consequences

- The BuildKit daemon runs privileged, as Docker's own builder container does; the build's steps run unprivileged inside it, in its network namespace. They keep `NET_RAW`, so the fence drops forged source addresses from the Workspace's bridge (ADR-0074).
- In Allow list mode a build needs its sources allowed: the registry of its base image (the Docker Hub preset) and its package mirrors (the apt, npm and PyPI presets, or their sites). The build log points to the Blocked sites.
- The classic builder resolves names through Docker's built-in DNS, which skips the resolver: in Allow list mode its steps still reach only addresses the resolver opened (so most fail), and a Block list does not apply to it. Docker has deprecated that builder; it is only the fallback.
- The image is loaded into the engine after the build (`--load`), which is slower for large images than the engine's own builder.
