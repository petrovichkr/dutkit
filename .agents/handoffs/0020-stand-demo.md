# Named stand transfer on a virtual UART

Status: demonstration complete; stopped for owner review. Date: 2026-12-04.
Frozen v1 checkpoint `d60b2dc`; integrated product code `3099e6d`.

## Scope and acceptance

[ADR 0014](../../doc/adr/0014-stand-lease.md) and the approved first slice of
[ADR 0015](../../doc/adr/0015-stand-lease-contract.md): reserve an entire stand,
use a normal terminal, then hand the stand to another principal after revocation.
TOML v1 and the old journal remain separate; no migration or physical I/O.

## Verification evidence

From the repository root on Linux x86_64, GNU Screen 5.0.2:

```
python3 .agents/scripts/check.py
cargo build --workspace --release --locked
python3 -B tests/stand_demo/demo.py --dutkit target/release/dutkit --dutkitd target/release/dutkitd
python3 -B tests/clients/poc.py --dutkit target/release/dutkit --dutkitd target/release/dutkitd
```

All passed. The stand demo observed BUSY for Bob over MCP, denial of Bob using
Alice's lease, hangup of Alice's open terminal on explicit release and on idle
15-second TTL, EIO/EOF on her retained descriptor, rejection of her stale attach
and a fresh GNU Screen exchange by Bob. The v1 smoke passed all nine checks.
See the [demo instructions](../../tests/stand_demo/README.md).

## Limits and next step

This is one mock UART and two DutKit principals under one local UID. No hardware,
host-service or remote-topology acceptance is implied. Unconfirmed stop blocks
the whole stand across restart; operator clearance of that new block is not
implemented. No old DB was migrated. Present the demo; await owner direction
before selecting a real stand, developing recovery clearance or extending scope.

Subsequent update: the owner provisionally accepted the software demo on the
reported results, without a personal rerun. Local mock stand recovery has since
been implemented; see the [operator procedure](../../doc/operator-socket.md).

Unattended follow-up (`a09a341`): the native workspace gate, named-stand demo
and v1 release smoke passed. The stand demo also passed on Debian 13.8 amd64
in a network-isolated container as a registered non-root user, using packaged
GNU Screen 4.9.1. See the [recipe and evidence](../../tests/stand_demo/debian.md).
This tested Debian userspace with host-built binaries, not a clean-host installer
or separate Unix accounts for Alice and Bob. The workflow at `9e5804a` adds the
stand demo to the Ubuntu x86_64 CI job.

The [published gate on `8a83c07`](https://github.com/petrovichkr/dutkit/actions/runs/47266690595)
passed both native architectures, including GNU Screen handoff on x86_64.
Two subsequent checks used the same `dutkitd` release binary:

- [Debian with separate Unix accounts](../../tests/stand_demo/multi_user.md):
  private bearer/PTY access denied across UIDs; successful stand handoff on release.
- [Native OpenCode 2.4.3](../../doc/stand-client.md): actual MCP discovery, acquire,
  BUSY, release and successor acquire/release with two principals. Tool selection
  came from a deterministic local model fixture, not a live inference provider.

This verifies the local mock paths for a terminal, automation and an agent.
The physical-stand boundary remains: choose the host, device/selector and allowed
operations (including serial port open and DTR/RTS behavior) before hardware I/O.
