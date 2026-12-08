# Create a pull request from a fork

## Goal
Create a pull request in the verified parent repository while pushing the head only to the fork.

## Progress
The host resolves a bounded matching local remote for the authoritative parent and returns it only
on an explicit parent read. The WebSocket test failed first with no parent remote and passed after
the change. The picker can select the parent remote, uses only its tracking branches and retains a
same-named fork head; its browser test failed first and then passed. The first browser attempt used
an unsupported test helper and is not the failing-first evidence. Contract generation passed six
tests. The parent choice is not yet wired into the actual create action.

NOT RUN: create-path integration, full gates and screenshot; implementation remains in progress.

The closed `prTargetParent` contract test failed first and passed after the additive field was
wired. The host re-reads parent metadata, matches the local parent remote, and pins both repository
identities. Before mutation and immediately before push it refuses a push destination other than
the fork. The targeted forge test failed first on a same-named base/head, then passed with the
fork head, parent base, automatic parent default branch and wrong-push refusal. A WebSocket
integration test passed after its harness was corrected to wait for the final command result
rather than a progress frame. The wrong-base existing-PR test failed first and passed after
filtering by the selected base. Browser tests cover local and capable remote submission, and a
fixture-backed Vite demo screenshot `gh33-fork-create.png` was captured; the underlying demo
emitted ResizeObserver and duplicate-key warnings. Full gates and changed-remote test are in progress.

The stack was rebased onto integration `aeaafb29b5` with GH-34 beneath this branch. The generated
contracts were regenerated and their six-test gate passed. The prior full wiring, browser,
typecheck and ratchet runs were on `71ff7ddfb2`; post-rebase gates remain to be run.
The picker also refuses to submit a parent selection if the host capability disappears; its
browser test passed. The parent remote lookup test confirms unrelated remotes are ignored and a
missing matching remote remains absent. The changed-remote precondition test passed.

A renamed fork test failed first because the previous CLI selector rejected a different repository
name. Parent-target creation now uses GitHub's REST pull-request endpoint with the verified base,
`head` and full `head_repo`, including organization-owned forks. The fake `gh` test passed with an
isolated home and verified the request fields; a mismatched response was rejected as an unknown
outcome. The previous lookup test was updated to ignore an unrelated renamed head rather than
refuse it, while still rejecting multiple push URLs. No live GitHub write was performed.

A race test failed first when `branch.pushRemote` changed after validation and the push was sent
to the parent remote. The action now carries the validated destination into the push step and
rechecks the fork URL immediately before pushing; the race test passes with the fork updated and
the parent unchanged. An unrelated full run had three VCS watcher timeouts while another Cargo
run was active (411 passed); it must be rerun serially after the final change.
A second race test failed first when `remote.origin.pushurl` changed after validation. The verified
push URL is now pinned in the child Git configuration without placing it in argv; a local Git
probe confirmed that the original remote name and tracking ref are preserved. All 12 focused
fork tests passed, including both config races and a renamed fork. The post-change WebSocket
integration rerun is waiting for the one-minute load to fall below 16.
The URL pin is checked after Git applies URL rewrites as well. The two configuration-race tests,
the renamed fork test, and the other focused fork tests all passed (12 tests). The child-only
configuration retains the original remote name and does not put the URL in process arguments.
Rebased with GH-34 onto integration `5e589ef96d`, preserving the fork-target field in the split
client-frame and decoder modules. The generated contract gate passed six tests after the move.
Prior full gates were on `aeaafb29b5`; post-rebase checks remain queued.
The existing Git status and action contract fixtures now exercise the parent-read and fork-target
fields. Contract generation passed six tests and the round-trip suite passed all 44.
On integration `5e589ef96d`, the generated and round-trip contract suites passed, workspace
typecheck, ratchets, v1-lift, 52 fake-host/port unit tests and 15 picker browser tests passed,
and all-target clippy plus `cargo check -p goat2-host-core -p goat2-host --tests` passed. Full
forge and wiring reruns on this base are waiting for the load gate. The fixture update affected
only contract test data and generated fixtures after the typecheck above.

On integration `5e589ef96d`, the final fork code passed all 417 forge tests, all 109 host-ports
tests, all 73 host wiring tests, the peer handshake, six generated-contract tests and 44 round trips.
All-target clippy, the host-core/host test-target check, workspace typecheck, ratchets, v1-lift,
52 fake-host/port unit tests and 15 picker browser tests passed. The first all-target clippy run
found a collapsible conditional; the corrected run passed. Formatting remains queued for the load
gate. The lane target reached about 21 GiB; no build artifacts or shared caches were deleted.
NOT RUN: full host-core, host-peer and host-ws test suites on this slice, and a live GitHub write.
Formatting also passed on the refreshed code.

Rebased the stack onto integration `44cdb94720`. On the refreshed code the helper's three
parent-lookup tests, 52 fake-host/port unit tests, 15 picker browser tests, formatting and
`git diff --check` passed. Vite reported unresolved optional optimize-dependency entries for
`use-sync-external-store` while the browser suite still passed. A Cargo test was stopped during
compilation when the load rose above the lane limit; no result is claimed for that run. The lane
target remained about 21 GiB and was not trimmed.
On the same integration, workspace typecheck, ratchets and v1-lift passed. A serial rerun
passed all 418 forge tests and 109 host-ports tests (plus its integration test).
The refreshed `cargo test -p goat2-host --test forge_wiring` run passed all 73 tests,
including the parent read, explicit target and fork creation cases.
The host-core/host test-target check and all-target clippy for contracts, host-forge,
host-peer, host-ports, host-ws, host-core and host also passed on `44cdb94720`.

Rebased the stack onto integration `8d524eb7b6`, preserving the new issue-read and existing
fork-parent operations. Formatting, diff whitespace, four helper tests, 54 fake-host/port unit
tests and 15 picker browser tests passed. Refreshed Rust checks remain pending.
Workspace typecheck, ratchets and v1-lift also passed on `8d524eb7b6`.
On this integration, contract generation passed six tests, round trips passed 44, and
`cargo check -p goat2-host-core -p goat2-host --tests` passed.
All-target clippy passed for contracts, host-forge, host-peer, host-ports, host-ws,
host-core and host on the refreshed integration.
The refreshed four-thread full forge suite passed all 422 tests; host-ports passed all 109
unit tests and its integration test. Host wiring is running.
The refreshed host wiring suite passed all 73 tests, including the verified parent target,
renamed-fork REST creation and explicit base-repository cases.
The refreshed peer-options handshake test also passed.

Rebased the stack onto `4ff50f2b10`, retaining deployment and repository-parent capabilities.
The four helper tests, formatting, diff whitespace, six contract generation tests, 44 round trips,
55 fake-host/port unit tests and 15 picker browser tests passed. The next host check was held
by the load gate at 18.87; earlier complete Rust gates were on `8d524eb7b6`.
Workspace typecheck, ratchets and v1-lift also passed on `4ff50f2b10`.
The refreshed `cargo check -p goat2-host-core -p goat2-host --tests` and all-target clippy
for contracts, host-forge, host-peer, host-ports, host-ws, host-core and host passed.
The four-thread full forge suite passed all 426 tests, host-ports passed 114 tests and its
integration test, and host wiring passed all 73 tests on `4ff50f2b10`.

Rebased onto integration `3e5939bfeb` with artifact and forge contracts combined. Contract
generation passed six tests, round trips passed 44, formatting, 55 fake-host/port tests,
15 browser tests, workspace typecheck, ratchets, v1-lift, and the host-core/host test-target
check passed. Full forge and wiring suites passed on `4ff50f2b10`; the new integration
refresh is in progress.
All-target clippy for contracts, host-forge, host-peer, host-ports, host-ws, host-core and
host passed on `3e5939bfeb`.
The four-thread full forge suite passed 426 tests, host-ports passed 114 tests plus its
integration test, and host wiring passed all 73 tests on `3e5939bfeb`.
The remote peer-options handshake test passed on the same integration.

Rebased onto `8b7c015b73`. A host compile caught the changed helper restoration signature;
the parent branch fix and updated generation fixture were carried here. The focused parent
dispatch test passed after an `E0063` failing-first compile. Contract generation passed six
tests and round trips 44; host test-target check, formatting, five helper tests, 56 fake-host/
port tests, 15 browser tests, workspace typecheck, ratchets, v1-lift and all-target clippy
passed. Full forge/ports and wiring were held by the load gate at 23.11; earlier full suites
passed on `3e5939bfeb`.
On `8b7c015b73`, the first full forge rerun passed 432 tests and failed
`subdir_edit_same_line_count_edit_and_new_subdir_push_live_revisions` after waiting 30 seconds
for `VcsStatusUpdate`; isolated and same-setting full reruns are in progress.
The isolated first watcher passed; the same-setting full rerun then passed 432 tests and
failed `tracked_files_under_common_build_dir_names_refresh_live_while_ignored_build_dirs_stay_quiet`
with the same 30-second `VcsStatusUpdate` timeout. Its isolated check and another full rerun
are in progress.
Both watcher cases passed in isolation; the subsequent four-thread full forge/host-ports
rerun passed all tests (433 forge, 115 host-ports plus its integration test), and host wiring
passed 74 tests on `8b7c015b73`.
The remote peer-options handshake test also passed on `8b7c015b73`.

A controlled host-swap regression failed first: after metadata was read for `github.com`,
the mock remote switched to an Enterprise host with the same repository names and the action
committed before refusing. The metadata read now retains its verified host and primary remote;
admission checks both, and push and create recheck the fork and parent identities. Three
controlled WebSocket tests passed: the admission swap refuses before committing or pushing,
a swap at the pinned-push boundary refuses the push, and a swap after PR lookup refuses
creation after the earlier push. No network write is used by these tests.
The first P1 fix made an existing pinned-push race test fail because it re-resolved the
branch's later default push remote before creation. Creation now rechecks the actual head remote
used by the push, along with the verified primary and parent identities. Focused fork and
host-swap reruns are in progress.

Restacked onto the landed GH-32 squash through GH-34. The first combined tests failed: after
choosing the parent, the browser still offered fork templates, and the host seeded `Fork template`
instead of `Parent template`. Template reads now use an additive parent-target field gated by
fork-create and template capabilities, resolve the verified parent remote on demand, and validate
selected templates against the same base tree used for creation. Both generated and manual
browser cases, the stale-choice loading case, the divergent-tree host test, the WebSocket parent
and automatic-base read, and all three host-swap tests passed. Contract generation (six), public
forge contracts (seven) and round trips (44) passed. Remaining full gates are running.
The merged parent-template change put `forge/host.rs` at 5,001 lines and failed the 5,000-line
ratchet. The two related template-read methods were moved into a dedicated host module; the
ratchet and host gates are rerunning.
A second failing-first test changed the host while the selected parent template was being read;
the action committed before noticing. The verified fork and parent are now checked again after
template discovery and immediately before the first mutation. The existing pinned-push race
fixture now changes its default remote at the actual pinned-push boundary, preserving its
original assertion that the verified fork, never the parent, receives that push.

Restacked onto fork-parent over integration `2786d14097`. Workspace typecheck, ratchets,
v1-lift, formatting, 57 fake-host/forge-port unit tests, 27 picker browser tests and the
three repository-parent helper tests passed on the restacked tree. The Rust and generated
contract files are byte-identical to the preceding `f0e3a7b25e` tree, where contract bless
(6 tests), contract round trips (44), host test-target check, strict all-target Clippy,
forge tests (443), host-port tests (117) and forge wiring tests (80) passed. The four
host-swap tests cover admission, template discovery, push and create boundaries.
The separate helper `check:v1` reports three upstream vendor drifts in files unchanged by
this slice; the repository v1 lift gate passes.

Restacked over landed fork-parent squash `a199bf71e6` and ported admission, parent reads,
and GitHub CLI creation into the split host modules. Workspace typecheck, ratchets, v1 lift,
formatting, contract bless (6), host test-target check, strict all-target Clippy, forge (444),
host-ports (122), forge wiring (81), fake-host/forge-port unit (59), and picker browser (27)
passed. The watcher case that has failed on this machine also passed in this run.
