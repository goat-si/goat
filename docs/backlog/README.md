# GOAT 2 backlog

Open bugs, review follow-ups and proposals by severity. The 2026-12-03 source audit uses `origin/goat2` at `c79d5e6668a`. Findings on unlanded branches name the lane revision explicitly. Operational observations are dated and attributed to the reporting lane or coordinator.

| Grade | Definition | Page |
| --- | --- | --- |
| P0 | Data loss, security hole, a blocker for every user or every merge, or UI that misstates a thread's state or blocks stopping or removing work | [P0](P0.md) |
| P1 | A merge gate or a primary user flow is blocked, or any other visible UI bug or GOAT 1 UX gap a person meets in daily use | [P1](P1.md) |
| P2 | Clear bug or user-visible GOAT 1 parity gap | [P2](P2.md) |
| P3 | Minor bug or edge case | [P3](P3.md) |
| P4 | Cleanup, technical debt or polish | [P4](P4.md) |
| P5 | Idea or proposal for future work | [P5](P5.md) |

- UI bugs are graded P0 or P1 while open, never lower (owner rule 2026-12-03: sloppy UI makes the product unpleasant to work in). When verified, cite the GOAT 1 behavior to lift (`file:line @ 916b5ccc1b2`).
- `OPEN` means no lane owns the fix. `IN-LANE <lane>` means the named lane owns the work, including work awaiting landing or a host. `PROPOSAL` means an owner decision is needed. `UNVERIFIED` marks a report or an aspect that the source and landing record could not settle. A proposal can have a higher grade when its decision affects a primary flow or merge gate.
- Before adding or changing an item, check the current `origin/goat2` log and source for squash landings. Record a path and line, source SHA or lane, status and a small next change. Use a dated report for operational items. Record source landing and app distribution as separate evidence. Remove resolved items after verifying the landing or release that closes them.
- [Structure gaps](../structure/90_gaps.md) owns existing architecture gap rows. Consult the open portions by ID: [3](../structure/90_gaps.md#L8), [A1](../structure/90_gaps.md#L12), [E-RACE](../structure/90_gaps.md#L15), [E2-MCPKEYS](../structure/90_gaps.md#L16), [G-INSPECT](../structure/90_gaps.md#L17), [P3G-PAGING](../structure/90_gaps.md#L18), and [MCP-ATT-TARGET](../structure/90_gaps.md#L22). Recheck their source before promoting a gap into lane work.

## Recently resolved

- Memory watcher ordering landed in `d7475dfdb47`. Mutators hold an internal mutation guard across disk I/O and watcher notification (`crates/goat2-host/src/memory/service.rs:1720` and `crates/goat2-host/src/memory/watcher.rs:1492`).
- The screen cancellation test now waits for startup before cancellation in `d7475dfdb47` (`crates/goat2-host/src/screen/supervisor.rs:397`). A later merge still recorded a waiver for this test in `8a0b04418db`; repeat reliability was outside this source audit.
- In-app macOS CUA responsible-process coverage landed in `edd35b1923b`. The test derives the expected channel from the enclosing bundle and retains both assertion paths (`crates/goat2-host/src/cua/permissions.rs:1503` and `crates/goat2-host/src/cua/permissions.rs:1534`). A later merge still recorded a waiver in `8a0b04418db`; in-app execution was outside this audit.
- The coordinator recorded lidge restored and all four lanes notified on 2026-12-03. N10 landed as `37f129f36e5` (`crates/goat2-host/src/dev_import.rs:854`), N12b as `d7475dfdb47` (`crates/goat2-host/src/memory/service.rs:1720`) and N16 as `a9bed88c6ae`. DF2's later lane state is unverified.
- The owner accepted prior Opus approvals on 2026-12-03. The coordinator recorded Codex Opus for new lane threads and terra for delegated reviews. The subsequent phone-scope landing `8a0b04418db` records those approvals and the resulting scope mapping (`crates/goat2-host/src/ws/phone.rs:779`).
