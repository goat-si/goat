# GOAT 2 backlog

Open bugs, review follow-ups and proposals by severity. Source paths were checked against `origin/goat2` at `4150381f75c` on 2026-12-03. Findings on unlanded branches name the lane revision explicitly. Operational observations are dated and attributed to the reporting lane or coordinator.

| Grade | Definition | Page |
| --- | --- | --- |
| P0 | Data loss, security hole, or a blocker for every user or every merge | [P0](P0.md) |
| P1 | A merge gate or a primary user flow is blocked | [P1](P1.md) |
| P2 | Clear bug or user-visible GOAT 1 parity gap | [P2](P2.md) |
| P3 | Minor bug or edge case | [P3](P3.md) |
| P4 | Cleanup, technical debt or polish | [P4](P4.md) |
| P5 | Idea or proposal for future work | [P5](P5.md) |

- `OPEN` means no lane owns the fix. `IN-LANE <lane>` means the named lane owns the work, including work awaiting landing or a host. `PROPOSAL` means an owner decision is needed. A proposal can have a higher grade when its decision affects a primary flow or merge gate.
- Before adding or changing an item, check the current `origin/goat2` log and source for squash landings. Record a path and line, source SHA or lane, status and a small next change. Use a dated report for operational items. Record source landing and app distribution as separate evidence. Remove resolved items after verifying the landing or release that closes them.
- [Structure gaps](../structure/90_gaps.md) owns existing architecture gap rows. Consult the open portions by ID: [3](../structure/90_gaps.md#L8), [A1](../structure/90_gaps.md#L12), [E-RACE](../structure/90_gaps.md#L15), [E2-MCPKEYS](../structure/90_gaps.md#L16), [G-INSPECT](../structure/90_gaps.md#L17), [P3G-PAGING](../structure/90_gaps.md#L18), and [MCP-ATT-TARGET](../structure/90_gaps.md#L22). Recheck their source before promoting a gap into lane work.
