# Cut 3E typed client helpers

Moved OpenCodex compatibility logic to `@goat2/client/opencodex-compat`, retaining the v1 import path and checking contract assignability in the shim. Added corresponding checks to the changed-file-kind, terminal-labels, and inline-skills shims from `a94a614f32`. Regenerated the lift inventory.

Client suite: 145 files, 1513 tests passed. Client, v1 shared and mobile typechecks passed. Lift check: 0 problems.

NOT RUN: remaining module moves and their associated tests; full workspace typecheck (assigned to lead).
