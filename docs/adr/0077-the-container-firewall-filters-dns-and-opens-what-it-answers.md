# The Container firewall filters DNS and opens only what it answered

A Container workspace's internet access stays open by default, but the user can switch its **Container firewall** to a Block list or an Allow list of domains. Domains are enforced through DNS: one long-lived resolver container per install of Abundio on each Docker engine (privileged, on the engine's host network, beside the **Network fence**, on a port no other install's resolver there uses, so a release and a dev build sharing an engine never replace each other's) answers every fenced container's lookups. In Block list mode it refuses a blocked domain's lookups and nothing more. In Allow list mode it answers only allowed domains and, for each answer, opens exactly those IPs in that Workspace's set for the answer's lifetime (at least five minutes); the fence lets a container reach only the IPs in its set. DNS to any other server is refused, so plain lookups cannot go around it. Rules are applied to a running container at once, and connections the new rules no longer allow are cut. Every container is made with its network's gateway as its nameserver (`--dns`), and the fence sends DNS for the gateway to the resolver: Docker's built-in DNS would otherwise ask the engine's nameservers from the engine's own network, where no fence sees it (found on a real engine). So the resolver answers in every mode, Open included (it just passes each question on), and switching mode never needs a new container. If the resolver cannot run, the container does not start, in any mode, as the fence already fails closed (ADR-0074). A container made before the firewall stays Open; Block or Allow list mode asks for Reset container first.

## Considered Options

- **Resolve each domain when the rules are applied.** Rejected: CDN addresses change all the time, so allowed sites would fail and blocked ones slip through.
- **IP ranges only.** Rejected: people know sites by name, not by address.
- **An HTTP(S) proxy.** Rejected for the reason in ADR-0074: many tools ignore proxy settings.
- **Block a blocked domain's IPs too.** Rejected: one CDN address serves many sites, so blocking one site would break unrelated ones.
- **A resolver per Workspace.** Rejected: one more container per Workspace to start and stop, for isolation the per-Workspace IP sets already give.

## Consequences

- Block list mode is a convenience, not a guarantee: DNS over HTTPS or a hard-coded address still gets through. The app says so; Allow list mode is the safe one.
- In Allow list mode an opened IP is open for every site that shares it (a CDN). Allow list cannot avoid this.
- Only the user changes the firewall and Port forwards, in the app. An Agent in the container cannot change them (as ADR-0072 keeps its reach).
- Every Container workspace now needs the resolver, so the app must carry an `abundio-server` for the engine's CPU (release builds carry both).
