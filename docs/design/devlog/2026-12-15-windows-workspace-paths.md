# Windows workspace paths

Baseline `f93cddacd2461da802ae176a1d67edc216f584c1`. Audit Desktop launch,
updates, client file lookup and host worktree paths on Windows. Leave home
resolution to the parallel lane. Preserve exact Git filenames and existing
registration checks. Both proposed changes passed independent design review.

## Client

GOAT 1 at `bd37d35b333b` has the same comparisons in
`packages/client-runtime/src/work-log/fileChangeDiff.ts:61` and
`packages/client-runtime/src/workspaceBasenameLookup.ts:99`.
At `0de984924e`, `packages/goat2-client/src/work-log/fileChangeDiff.ts:44`
normalizes drive letters before choosing the matching strategy. A nested
reverted file no longer selects a root file with the same basename.
`packages/goat2-client/src/shared/workspaceBasenameLookup.ts:100` prefers
exact spelling and retains ties when matching qualified Windows chat links.

Observed on Windows with Node 24.19.0. The two changed Vitest files had
three failures on the baseline and five passes after the edits. A scratch
filesystem probe confirmed the drive and case variants named the same file.
The patch selection changed from the wrong root file to null, and the link
changed from null to the actual nested file. `pnpm --dir packages/goat2-client test`
passed 2,471 tests and `pnpm -r typecheck` exited 0.

## Host and Desktop audit

The baseline path filter exposed two failures. At
`crates/goat2-host-worktree/src/worktree/list.rs:161` a verbatim Windows
path retained its trailing Git metadata directory. At
`crates/goat2-host-ports/src/core/command_receipts.rs:857` a POSIX fixture
expects an absolute path without a drive. The latter does not demonstrate
a failure for a native Windows request.

Desktop launch, path, deep link, drag and Windows updater tests passed 94/94
on Node 24.19.0. On Node 22.14.0 three updater tests failed. A direct probe
observed zero device ID from lstat and a nonzero ID from the open handle
only on that older runtime. Leave the updater identity checks intact.

At `99c56175af`, `crates/goat2-host-worktree/src/worktree/list.rs:161`
uses the existing plain-path conversion and Git separators on Windows.
GOAT 1 `bd37d35b333b` parses the listing at
`apps/server/src/vcs/worktreeListParsing.ts:7` without this Rust canonicalization.
The Windows regression initializes a real repository and reads the line form
from Git 2.52.0.windows.1. Against unchanged Rust, the new test and existing
registration test failed (95 passed). After the change,
`cargo test --locked -p goat2-host-worktree` passed all 97, including the
wrong-main rejection. The normal NUL-delimited route is unchanged.

Observed with `cargo test --locked` on the host libraries using filters
`path windows win32` before the Rust fix. Assets passed 20, core 12,
ports 27 with the fixture failure above, worktree 5 with the registration
failure, CLI matched none. Running the full CLI library passed all 97.
Web chatMarkdownFileLinks passed 9 tests. `pnpm check:ratchets` passed
with 91,477 host-core lines and 15,124 prompt bytes on the client change.
`cargo fmt --all -- --check` hit Windows error 206. Batched rustfmt checks
covered 644 targets and `cargo fmt -p goat2-host-worktree -- --check`
passed after the Rust change.

Review of `e3871d0ef7` found a POSIX regression in the initial client
change. A Git directory literally named `c:` lost its spelling. A new
test failed there and all six focused tests passed after restricting
drive folding to the workspace prefix comparison. The worktree suite
and all-target Clippy with warnings denied passed on that reviewed SHA.

NOT RUN: Git 2.31–2.35 binaries, packaged Electron and CI. The native
test exercises the fallback parser directly using current Git line output.
