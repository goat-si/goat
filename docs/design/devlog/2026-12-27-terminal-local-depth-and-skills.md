# Embedded terminal inheritance, local launch depth and skill retention

## Scope and audit

Base `0635d14af2c959aa9fed584c39a1944c67e31c3e`. Code inspection found two sources
of terminal environment variables. The embedded core inherits the host at
`crates/goat2-host-terminal/src/terminal/service/hc_process.rs:312`. The separate
relay at `crates/goat2-host-terminal/src/terminal/service/launch.rs:103` sends
the engine's merged map (for example `crates/goat2-engine-codex/src/engine/factory.rs:230`).
That map does not retain provenance for explicit values identical to inherited ones.

WSL discovery is in `crates/goat2-host-kit/src/wsl.rs:429-460`. It requires three
columns and parses only the second as state. Its UNC segment reader at lines
580-605 preserves spaces and rejects traversal. Locality already accepts canonical
Windows verbatim paths in `crates/goat2-host-kit/src/wsl/locality.rs:65-73`.
The direct parser did not. Terminal restore in
`crates/goat2-host-terminal/src/terminal/service/sessions.rs:216,283` and cleanup in
`crates/goat2-host-terminal/src/terminal/service/close.rs:402-459` can touch a share
just to compare paths.

Local task creation delegates to thread start at
`crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/task_create.rs:339-374`.
The existing worker refusals remain in force. Local launches record the launcher
with no environment id at `crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/thread_launch.rs:581-594`.
GOAT 1 at `bd37d35b333b06b79ef3de8c69716730300e1510` uses the same convention in
`apps/server/src/mcp/ThreadLaunchMcpService.ts:634-646` and skips oversized skills
at `apps/server/src/skills/GlobalSkills.ts:147`. No code was lifted.

MCP definitions and skill text have independent budgets. There is no mixed pool
of workflow, subagent and MCP summaries. The skill index in
`crates/goat2-host-skills/src/skills/budget.rs:139-149` and turn injection in
`crates/goat2-host-skills/src/skills/turn.rs:377-403` already skip oversized items.
The latter is the production path. Checkpoint rendering and the bounded active
branch scan are in `crates/goat2-host-ports/src/core/pre_compaction.rs:104-125,204-239`.

## Verification

On the base, the new core inheritance, WSL alias and verbatim UNC regressions
failed. The state-column test passed with misleading distribution names.

The terminal fix is in 27cf20ea4d76, local dispatch in
aab32268bb7a, and skill handling in 10b99021a9c4.
The initial dispatch test accepted an unwanted sixth child. The red tests also
showed a missing failure class, a relayed VTE hint, no checkpoint manifest,
and global entries displacing workspace entries. Nine focused checks passed
after the first changes with VTE_VERSION set, including explicit override,
checkpoint redaction, and skill packing. A subsequent local symlink fixture
failed before adding inspection of Windows link targets.

The local walk counts parent and same-machine launcher links from depth zero,
stops at a peer, and refuses unverifiable ancestry. It does not relax the
worker limit, count a replay as another spawn, or introduce a new setting.
Skill selection retains the original presentation order and keeps the
existing built-in pool. The reminder relies on successful structured reads
in the bounded active history, without parsing arbitrary commands or copying
tool outputs.

NOT RUN: Live Windows WSL and packaged desktop checks on this Linux host.
Full local verification and review are recorded in the delivery report.

## Independent review and follow-up

Review of 70a25dcb8fc89fc58b6dc5af74f7ba3138c67633 found that repeated unlinked
launches reset the depth and that nested local links could point through a WSL
share. Both regressions reproduced before repair. The initial suite also caught
an overbroad UNC parser that accepted a forward-slash prefix. 1121e2c91ddc
preserves strict parsing and follows link targets from their roots. The extracted
link test passed with both a direct target and a relative chain on Linux.

5e15d067f462 reserves numeric depth before creation and keeps it separate
from reporting links. The dispatch ledger defaults old records to an empty map,
prunes deleted cards while keeping in-flight reservations, and refuses new entries
at 16,384 live records rather than dropping depth for a live thread. The in-flight
set is process-local. The new round covers replay compatibility and pruning.

Round two on dcac15777e8baf587ef601f9a1794806d717520d confirmed the previous
repairs and found one more path. Detaching an idle worker promotes it to a user
thread. The new regression observed the next depth reset to one. The other 870
dispatch tests that ran passed. Local worker creation now reserves the same
numeric depth before publishing its card. The regression covers both task
entry points, detachment and reopening the persisted ledger. Two review rounds
used. NOT RUN: a third review, per the repository limit.

The primary suites passed on 65682a1841e0c0e59b67abef00b521387ea7e54a, including
the detached-worker regression (1,591 passed, five ignored). The additional skills
suite found that moving workspace entries across built-in slots could starve
built-in guidance. Restricting scope ordering to custom slots fixed that case.
Four focused skill tests passed together, covering built-in isolation, workspace
priority, presentation order and oversized omissions.
