# ADR 0004: Composable deployment roles and NAT connectivity

Status: accepted by the owner on 2026-12-02 (requirements, not implementation).
Date: 2026-12-02

## Context

The owner requires hardware access and agent execution behind independent NATs,
with the engineer working at the gateway, at compute, or at another machine.
The former three-role description did not explicitly model the engineer's
workstation or provide a complete route to a NAT-hidden compute SSH endpoint.
The normative requirements are TOP-01–09 and the acceptance matrix in
[specification §2](../dutkit-spec.md).

## Decision

Owner clarification on 2026-12-02 establishes the architectural foundation:
gateway is always the MCP/API tool server; compute is its client. SSH connection
initiation is a transport detail, not a reversal of these application roles.
Workstation is the interactive SSH client of compute.

With direct LAN reachability, compute initiates SSH to gateway and locally
forwards its loopback MCP/API endpoint; workstation connects to compute SSH.
Gateway is both SSH and MCP server in this baseline. Reverse forwarding in LAN
is unnecessary. The [LAN illustration](../assets/lan-client-server.svg) shows
this baseline and distinguishes the two SSH connections from MCP requests.

Machine SSH access is forwarding-only, with separate credentials from engineer
interactive access. Deny shell/exec/subsystems including SFTP, PTY, agent/X11
forwarding and TUN/TAP. Restrict destinations, remote listeners and forwarding
directions to each route. Gateway LAN access permits local forwarding only;
bastion accounts permit precisely the required local/reverse channels and no
shell. Keep reverse listeners loopback-only. Do not claim that bastion can
validate a reverse tunnel's client-side destination. Authenticate MCP/API
separately and retain core authorization and least-privilege daemon OS access.
See specification §2.2 for configuration constraints and negative acceptance.

Model four composable deployment roles, not four mandatory physical machines:

- `gateway`: hardware, dutkitd, adapters, runtime SQLite and lab policy.
- `compute`: AI agent, builds, tests and persistent tmux/zellij session.
- `workstation`: engineer's terminal and SSH client; dutkitd is not required.
- `bastion`: reachable public OpenSSH endpoint and restricted forwarding routes.

A host can have one or multiple roles. Co-location removes unnecessary network
hops, but does not bypass authentication, policy or leases, or create another
independent hardware/SQLite owner. Deployment roles are not access-control roles.

For separate NAT-hidden hosts, keep two logical channels:

1. Agent to hardware: gateway initiates reverse MCP/API forwarding to bastion;
   compute initiates local forwarding from bastion to its local MCP client.
2. Engineer to agent: compute initiates reverse forwarding of its SSH endpoint
   to bastion; workstation connects through bastion to compute's SSH and session.

Only bastion's agreed SSH endpoint is public. Forwarded ports and MCP/API remain
loopback-only. Verify SSH host keys and authenticate MCP/API separately. A pure
bastion has no DutKit runtime DB, hardware adapters or application logic. If it
shares a host with another role, that role retains its own responsibilities.

Disconnecting workstation must not terminate the agent session or hardware
tunnel. Tunnel loss is not evidence of hardware safe stop or grounds to clear
an uncertain operation. Direct routes are allowed when available, but cannot
replace acceptance of the required NAT scenarios.

Exact role-set CLI/config syntax, credentials provisioning, supported hosts and
service plans remain to be agreed before their respective implementation slices.
No SSH/system configuration changes are authorized by this requirements decision.

## Alternatives

- Three roles with an implicit workstation: rejected because the engineer's
  location, access route and dependencies remain ambiguous.
- One role per physical host: rejected; unnecessary hosts and self-tunnels must
  not be required when roles share a machine.
- Public compute/gateway endpoints or a mandatory VPN/cloud broker: not the
  required model; use outbound OpenSSH through an agreed bastion instead.

## Consequences

Lifecycle plans and diagnostics must understand explicit host-to-role mapping
and both channels, avoid duplicate services and preserve foreign configuration.
[Roadmap stage E](../roadmap.md) includes NAT and co-location acceptance.
The [diagram](../assets/nat-engineer-workstation.svg) illustrates separate hosts;
its ports are examples, not an implemented configuration contract.

The owner-approved [local mock-only PoC](../poc.md) remains narrower than MVP.
This decision does not silently expand its prepublication acceptance to SSH.
PoC completion cannot be presented as evidence of topology compliance.

## Verification

Required: LAN-01, NAT-01–03 and COLOC-01–03 in specification §2.4, using mock hardware,
actual restricted routing and a real MCP client. Include independent channel
disconnect/recovery, session reattachment, host-key failures, port conflicts,
authentication, contention/TTL/recovery and listener-exposure checks. Machine
keys must fail shell/exec/SFTP and unauthorized forwarding attempts. Test MCP
authentication independently of SSH. Key revocation and active-channel teardown
are separate checks; removing an authorized key does not terminate an existing
connection.

Not implemented or verified end-to-end. Existing internal core/mock tests do
not establish SSH, NAT, lifecycle or real-hardware support.
