# Local credential administration (Linux)

`dutkitd credentials` is a trusted local administrator utility, not an HTTP/MCP
tool. It does not start the gateway, open runtime SQLite, or access hardware.
The administrator assigns the principal and remote role; no operator role can
be issued. Bearers have no automatic expiry: revoke them explicitly.

Create private directories yourself (owner UID, exactly 0700), then use absolute
paths outside the repository:

```sh
dutkitd credentials init --store /private/admin/credentials.json
dutkitd credentials issue --store /private/admin/credentials.json \
  --credential-id alice-laptop --principal alice --role tester \
  --token-file /private/client/alice.token
dutkitd credentials revoke --store /private/admin/credentials.json \
  --credential-id alice-laptop
```

`observer` and `tester` are the only roles. IDs follow the existing protocol ID
validation. `init` exclusively creates an empty store; it never replaces one.
`issue` and `revoke` require an existing valid store. Duplicate issuance and
revocation of an absent identifier fail. Issuance preserves other records and
writes only digests to the store. A generated token is written only to a newly
created 0600 output file (64 lowercase hexadecimal characters, no newline).
Existing output files, symlinks and hardlinks are never overwritten. Configure
the gateway and client to use these files through their existing protected-file
options; a running gateway reconciles changed file contents, not a timestamp or
an issuance counter. Do not copy raw tokens into arguments, logs or source control.

## Filesystem guarantees and limits

All path ancestors are descriptor-walked without symlinks. Ancestors must belong
to the current UID or root and not be group/other writable, except root-owned
sticky temporary directories. The immediate parent must belong to the current
UID and be exactly 0700. Existing store/lock files must be regular files owned
by that UID, exactly 0600 and single-linked. Store reads are bounded to 1 MiB;
the credential schema additionally limits records to 4096. Unsafe/read-only,
malformed and oversized stores fail without issuing a token.

Updates take an exclusive advisory `flock` on the persistent 0600
`<store-name>.lock` sidecar in the same private directory. Do not delete, replace
or independently edit this lock while administrators are running. Independent
admin processes serialize the entire read/modify/publish operation. This is not
a SQLite lock. Arbitrary same-UID processes and root are trusted; advisory locks
cannot stop them from deliberately racing writes or replacing private directories.

Store publication writes an exclusively created, randomly named `.dutkit-*.tmp`
file, syncs its contents and directory, checks old-target identity/ownership/mode/
link count/size/timestamps, and uses descriptor-relative atomic rename. Init uses
no-replace rename. The directory is synced again after publication. Token file
contents and their directory are synced before publishing the digest. No secret
is printed, serialized in diagnostics, or included in command Debug output.

Failures can leave task-created temporary files or an unregistered token file;
the utility does not unlink them, avoiding deletion of foreign replacements.
Before removing remnants, stop concurrent administration and inspect them as
the trusted administrator. Never infer registration from a token file's existence.
There is no automatic retry.

## Output and exit status

Success is exit **0**, empty stderr, and one stdout JSON object containing only
`event`: `credentials_initialized`, `credential_issued`, or `credential_revoked`.
Failure is exit **1**, empty stdout, and one stderr JSON object with `event:error`
and exactly one of these `message` strings:

| Message | Meaning |
|---|---|
| `credential administration unavailable or unsafe` | Path, permissions, lock or filesystem operation refused; no successful issuance reported. |
| `invalid credential operation or store` | Schema/ID/record validation, duplicate ID, randomness/issuance failure, or absent revoke target. |
| `credential store unchanged; unregistered token file may remain` | Token creation succeeded, but token persistence or pre-publication store work failed. The new bearer is not registered. |
| `credential store published; durability unconfirmed; do not retry issuance` | Rename succeeded but final directory sync failed. The new store is visible; a token may be active. Retain the output token, inspect the store, and resolve durability before proceeding. |

Argument errors exit **2** with generic JSON stderr message
`invalid command arguments`; rejected values are not echoed. Help/version exit
0 with ordinary textual stdout. OS/parser details, paths and secrets are omitted
from error diagnostics.

Atomic visibility is not a two-file power-loss transaction. In particular, a
post-rename sync failure cannot truthfully guarantee an inert token, so it has
the distinct publication-uncertain diagnostic above. Process termination and
storage faults also require administrator inspection; this utility does not
claim crash/power-loss recovery or supported-network-filesystem guarantees.

For separate gateway and client Unix accounts, see the [tested delivery
procedure](../tests/stand_demo/multi_user.md). It transfers the issued bearer
through a private pipe into a new client-owned file without printing it.
