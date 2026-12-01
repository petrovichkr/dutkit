# Composable deployment roles and NAT requirements

Status: complete
Date: 2026-12-02
Base commit: 067b3cc

## Scope and acceptance

Owner requested primary requirements for NAT connectivity, a separate-workstation
illustration, and a fourth composable deployment role. Documentation-only scope:
four roles, explicit tunnel initiators, both logical channels, acceptance matrix,
and a clear distinction between target requirements and implemented behavior.

## Current state

- Subsequent owner clarification: gateway is the tool server, compute its client,
  regardless of SSH initiation direction. Baseline LAN uses compute-to-gateway
  SSH/local forwarding; NAT uses gateway reverse MCP and compute reverse SSH plus
  local MCP forwarding via bastion. Machine SSH must be forwarding-only with
  route-specific permissions, separate from engineer interactive credentials.
  Both illustrations now reflect this foundation: LAN was redrawn with compute
  initiating local forwarding to gateway; NAT explicitly labels SSH and MCP roles.
  Specification adds LAN-01 and negative SSH acceptance; roadmap stage E now
  sequences LAN, NAT and co-location checks with mock and actual MCP clients.

- Specification v1.4 §2 defines gateway/compute/workstation/bastion, TOP-01–09,
  and NAT-01–03/COLOC-01–03. Hosts can combine roles; access roles are separate.
- ADR 0004 records the owner's accepted requirements, not implementation approval.
  README, documentation map, roadmap and PoC scope are synchronized.
- Editable SVG and rendered PNG in doc/assets/nat-engineer-workstation.* show
  four separate hosts; upper arrows are SSH initiators, lower paths are requests.
- Runtime code and system/SSH configuration unchanged. Implementation baseline
  remains 067b3cc; see 0006-mock-worker.md for its tests and open contracts.
- Owner subsequently requested a local commit and a fresh-agent continuation
  prompt. No publication/push authorized. The existing local mock-only PoC remains
  unchanged; NAT acceptance is mandatory for MVP.

## Verification evidence

- `python3 .agents/scripts/check.py --docs-only`: PASS repository structure and
  documentation; Rust checks explicitly skipped for documentation-only changes.
- `git diff --check`: PASS.
- `rsvg-convert --output doc/assets/nat-engineer-workstation.png
  doc/assets/nat-engineer-workstation.svg`: rendered successfully; PNG visually
  inspected. ElementTree parsed SVG and Pillow verified PNG integrity.
- No new Rust, SSH/NAT, real MCP client or hardware tests: documentation changes
  cannot demonstrate those unimplemented capabilities.
- Both LAN and NAT SVGs were rendered with rsvg-convert and visually inspected.
- Owner started Docker on this host and authorized its use for isolated testing.
  `docker info --format '{{.ServerVersion}}'`: PASS, server 29.9.3 accessible.
  No containers or networks were created in this documentation session.

## Open decisions / blockers

Role-set CLI/config syntax, host provisioning and target SSH service plans remain
open. Moving NAT acceptance into prepublication PoC needs separate owner approval.
HTTP/MCP/CLI, credentials and reconciliation blockers remain as in handoff 0006.

## Next step

Continue the bounded implementation from handoff 0006 under specification v1.4.
Do not treat the diagram as implemented config or local mock tests as NAT proof.
Before stage E agree role-set syntax and verify the full topology matrix on mock.

## Docker test environment

Use the available Docker service for reproducible mock, real HTTP/MCP/CLI and
OpenSSH integration tests, then LAN-01/NAT-01–03/COLOC-01–03 and failure injection.
Separate container networks with enforced routing/ingress restrictions must
model independent NATs; a shared bridge alone is not NAT acceptance. Distinguish
a transport-only fixture from actual DutKit end-to-end acceptance. Record image
versions, commands and results. Remove only task-owned test containers/networks;
preserve unrelated workloads and avoid host SSH/firewall/service changes.

Docker is a development/test dependency, not a required product runtime. It does
not automatically prove target-host systemd lifecycle, kernel/udev behavior,
architecture support or physical USB behavior. Use disposable VMs/approved hosts
for remaining OS-specific acceptance when needed. Ask before actual USB device
passthrough or hardware operations; no implicit flash/reset/power changes.
