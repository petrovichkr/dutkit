# Review workflow

Read the requested diff and its callers/tests. Report findings with severity,
file/line, a concrete failure scenario, and a suggested fix. Distinguish bugs
from proposals and missing evidence. If no findings remain, say so and identify
which verification was actually performed.

Review relevant boundaries:

- **Contracts:** CLI/API/MCP equivalent DTOs and domain errors; stable exit codes;
  JSON stdout contains only results; unknown fields rejected.
- **Authorization:** principal derived from credentials, roles enforced on tools
  and resources, local operator endpoints unavailable remotely.
- **Concurrency:** logical IDs of one board cannot bypass exclusivity; expiry,
  cancellation, release and hotplug serialize with operation startup.
- **Recovery:** uncertain outcomes survive restart; failed cleanup does not mark
  a device ready; reconnect does not repeat a side effect.
- **Identity:** ambiguous matches rejected; identity checked before I/O; replug
  does not revive an old lease for another physical device.
- **Bounds:** UART buffers, cursors, request sizes, timeouts, queues and rate
  limits; binary data and truncation behave predictably.
- **Lifecycle:** plan/apply consistency, manifest ownership, external edits,
  rollback, preserved data, disabled services remain stopped.
- **Evidence:** tests exercise failure and concurrency; mock results are not
  presented as hardware acceptance; docs match implemented behavior.

Run [verification](verify.md) appropriate to the change. Do not modify the code
during a review-only task unless requested.
