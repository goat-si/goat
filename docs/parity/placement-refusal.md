# Placement refusal: full or cordoned frees the attempt (GOAT 2 difference)

Owner decision 2026-11-30 (lane R-H): when the target answers that it is full or cordoned, the attempt settles as
not started and the placer may send a new attempt to another machine at once. GOAT 2 differs from v1 here on purpose.
Only an answer the placer never got (timeout, lost connection, a pending or ambiguous reply) keeps the attempt unknown
and pinned to that target until the target's fenced not started arrives. Reason: "machine full" is common, and
pinning work to a full machine stalls it with nothing running anywhere.

**v1.** Admission refuses a new key for cordon or capacity without writing a row
(`apps/server/src/fleet/admission/PlacementReservations.ts:199-208`), and the placer frees a new attempt only on
`placement_not_started` (`apps/server/src/fleet/admission/PlacementPlacer.ts:254-264`); `placement_full` and
`placement_cordoned` (`apps/server/src/fleet/admission/PlacementLaunch.ts:94-105`) leave the attempt unknown, so
every later resolve resends the same key to the same full machine.

**GOAT 2.** The refusal is made authoritative the same way a not started is: the target writes a **fenced row** for the
refused key (`goat2/crates/goat2-fleet/src/admission.rs:305-319`) and answers from it, a not started that names the
refusal (`goat2/crates/goat2-fleet/src/admission.rs:128-153`). A late or repeated copy of that key is answered from the row
and can never be admitted there, even once the machine has room, so the placer settling it as not started cannot cause a
duplicate run. The placer writes PlacementNotStarted and reports which refusal it was
(`goat2/crates/goat2-fleet/src/placement.rs:204-245`); the control record then creates the next attempt for whichever
target the placer picks (`goat2/crates/goat2-control/src/state.rs:682-722`). Refusals with no row stay unknown, as in v1:
expired (its outcome is not known on that machine), from the future, and over the per-placer bound.

| Target answer | v1 placer | GOAT 2 placer |
|---|---|---|
| started | started | same |
| fenced not started (launch failed or owner lost) | not started, new attempt allowed | same |
| full, cordoned | unknown, pinned to that target | **not started (fenced row), new attempt allowed at once** |
| expired, future, placer bound | unknown, pinned | same |
| pending, conflicting, store unavailable, no answer (timeout, lost connection) | unknown, pinned | same |

**Checked by** `goat2/crates/goat2-fleet/src/admission/tests.rs:154-176` (a late copy of a refused key never starts, even with room),
`goat2/crates/goat2-fleet/src/placement/tests.rs:123-150` (full and cordoned settle not started) and
`goat2/crates/goat2-fleet/src/placement/tests.rs:152-179` (no answer, unfenced refusals and ambiguous replies stay unknown).

## The key has no sender (GOAT 2 difference)

**v1.** A reservation is keyed by placer, owner, attempt and stamp (`apps/server/src/fleet/admission/PlacementReservations.ts:23-30`,
`apps/server/src/fleet/admission/PlacementReservations.ts:172-177`), the placer taken from the session. That is safe there because each v1
placer keeps its own attempt history (`apps/server/src/fleet/admission/PlacementAttempts.ts:9-13`): no other machine resends its attempts.

**GOAT 2.** The attempt lives in the shared control record (`goat2/crates/goat2-control/src/state.rs:682-722`), so after a failover
another machine may recover the same unknown attempt and resend it. With the sender in the key, that resend would be a new key on the target
and could start the launch a second time, or slip past the fenced row a full machine left. The key is therefore the record's own attempt
identity, owner, attempt, stamp and the fence of the entry that created it (`goat2/crates/goat2-fleet/src/admission.rs:28-45`); the
first sender stays on the row only for the per-placer bound. **Checked by** `goat2/crates/goat2-fleet/src/placement/tests.rs:221-274`
(placer B's resend after A's lost answer is answered from A's row, admitted or fenced full; it fails when the target keys rows by sender).
