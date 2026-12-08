# Fork parent repository metadata

## Goal
Read the authoritative GitHub parent repository for fork workflows using the existing
credential-scoped forge transport, preserving the distinction between non-fork and unavailable.

## Progress
The bounded helper reader validates requested and returned repository identities and rejects
incomplete fork evidence. `node --test apps/forge-helper/test/github-repository-parent.test.ts`
failed first because the reader did not exist, then passed two fake-transport tests.
The reader is not yet wired to the helper RPC, host, contracts, or a consumer.

NOT RUN: host, contract, browser and workspace gates; wiring remains in progress.

The helper RPC `repository.parent` is wired through the credential-bound GitHub adapter and
validates returned identity and allowed fields. Its fake-driver RPC test failed first and passes;
the three helper tests and `pnpm --filter @goat2/forge-helper typecheck` pass. Host and UI
wiring remain outstanding.

The base picker can display a reported fork parent or a lookup failure, with strings in nine
locales. Its focused browser test failed before the indicator and passed afterward. The picker
callback is not yet connected to a host command; it is not advertised by the app yet.
The create dialog now passes the reader only when the host advertises support. A dialog-level
browser test failed before that connection and passed after it. The production host port and
host read are still outstanding.

The WebSocket host test failed first on the missing `git_repository_parent` capability, then
passed with an explicit status read backed by a repository-scoped credential-fenced helper RPC.
The generated contract gate passed six tests, and `cargo check -p goat2-host-core -p goat2-host
--tests` passed with the target peer capability and old-peer refusal. A remote dialog test failed
first and passed with peer capability gating; a known GitLab test failed first and passed after
suppressing the GitHub-only read. Nine picker browser tests pass. Full gates and a real helper
transport test remain outstanding.
The helper transport test now verifies the credential-fenced `repository.parent` frame contains
no fabricated PR number, and the decoder rejects wrong, malformed and self-referential parent
identities. `cargo test -p goat2-host-forge repository_parent_` passed both focused tests.

On this code, workspace typecheck, v1-lift, formatting, the fake-host and forge-port unit
checks (51 tests), and the base-picker browser suite (nine tests) passed. Ratchets first rejected
the Korean fork wording; after using the established term, `pnpm check:ratchets` passed.
The target peer's options handshake test passed. A temporary Vite demo fixture captured
`gh34-fork-parent.png`; the underlying demo emitted ResizeObserver and duplicate-key console
warnings. The fixture files were removed after capture. Clippy and the complete Rust suites are
still in progress.
After rebasing onto `71ff7ddfb2`, the helper test exposed that a GitHub response naming the
repository as its own parent was accepted by the JS layer. It failed first, and now both the
reader and helper RPC reject that contradiction; all three helper tests pass again.

On the `71ff7ddfb2` integration base, generation, the complete contracts suite (including 44
round trips), all 409 forge tests, and all 71 host wiring tests passed. Workspace typecheck,
ratchets, formatting, v1-lift, the combined fake-host and forge-port unit suite (52 tests), and
nine picker browser tests passed. The on-demand helper test was rerun after its self-parent
fix, and the fixture screenshot remains available for review. All-target clippy and the exact
host-core/host test-target check are being repeated after the rebase.
All-target clippy for contracts, host-forge, host-peer, host-ports, host-ws, host-core and host,
and `cargo check -p goat2-host-core -p goat2-host --tests`, passed on the rebased code.
NOT RUN: the complete host-core, host-peer, host-ports and host-ws test suites on this slice;
the focused peer handshake, WebSocket handler and helper transport tests passed as described.
Rebased onto integration commit `aeaafb29b5`; the combined generated contract was regenerated
and its six-test gate passed. The earlier complete gates above were on `71ff7ddfb2`.
NOT RUN: post-rebase full Rust and web gates; these are queued for the refreshed stack.
Rebased onto integration `5e589ef96d`; the additive fields were moved into the split client-frame
and decoder modules. Contract generation passed all six tests after that move. Earlier full
gates remain recorded against `71ff7ddfb2`; post-rebase gates are queued.
On `5e589ef96d`, the complete contracts suite (including all 44 round trips), all 413 forge tests,
all 71 host wiring tests, the target-peer handshake, all-target clippy, the host-core/host test-target
check, formatting, workspace typecheck, ratchets, v1-lift, 52 fake-host/port unit tests and nine
picker browser tests passed. Full host-core, host-peer, host-ports and host-ws suites were not run
on this branch. The lane target reached approximately 22 GiB; no build artifacts were deleted.

Rebased onto `8d524eb7b6`, preserving the independently added issue-read helper and parent-read
paths in shared interfaces and tests. Parent and issue helper tests passed (four total), contract
generation passed six tests, round trips passed 44, fake-host/port unit tests passed 54, and
formatting passed. The host test-target check and remaining refreshed gates are pending.
On `8d524eb7b6`, workspace typecheck, ratchets, v1-lift, all-target clippy, and the
host-core/host test-target check passed. The standalone full forge suite passed all 418
tests and the host wiring suite passed all 71 tests. The picker browser suite passed nine.

Rebased onto `4ff50f2b10`, preserving deployment and parent helper capabilities. Four helper
tests, formatting, 55 fake-host/port unit tests, nine browser tests, workspace typecheck,
ratchets, v1-lift, six generated-contract tests and 44 round trips passed. The standalone
host check was held by the load gate at 16.94. Earlier full Rust gates were on `8d524eb7b6`.

Rebased onto `3e5939bfeb`. Helper tests (four), formatting, contract generation (six),
round trips (44), fake-host/port unit tests (55), browser tests (nine), workspace typecheck,
ratchets, v1-lift, all-target clippy and the host-core/host test-target check passed. The
standalone forge suite passed 422 tests and host wiring passed 71 tests.

After rebasing onto `8b7c015b73`, the host test-target check failed to compile because the
new quota integration changed `restore_frame` to require the active helper generation.
The parent dispatch now passes that generation, matching the other scoped reads. Verification
of the fix is in progress.
The focused parent-dispatch test then failed to compile with `E0063: missing field restored`
in its fake helper generation. The fixture now initializes the new per-generation state;
the focused test will be rerun.
On `8b7c015b73`, the first full forge run passed 428 tests and failed
`cli_git_stage_commit_and_branch_checkout_stream_status_and_branch` while waiting 30 seconds
for `VcsStatusUpdate`; isolated and full reruns are in progress. The parent dispatch focused
test passed after the `restored` fixture fix.
On `8b7c015b73`, the isolated watcher passed and the four-thread full forge rerun passed
429 tests; host wiring passed 72. Contract generation passed six, round trips 44, the
host-core/host test-target check and all-target clippy passed, as did formatting, five helper
tests, 56 fake-host/port tests, nine browser tests, workspace typecheck, ratchets and v1-lift.

Restacked onto the GH-32 squash `b4ad334a5e`, preserving both template and repository-parent
wire fields and target-peer capabilities. Combined contract generation passed six tests and
round trips passed 44; workspace and host gates are running.
The first combined ratchet found `forgePort.ts` and its test just over 1,000 lines. The shared
PR identity functions and the existing test harness were moved into small modules; the 57
fake-host/port unit tests and 18 combined picker browser tests passed again. Ratchets are
being rerun.
Thread branch and PR ordering helpers were also moved into a small selection module so the
stacked fork-create changes remain below the file-size ratchet; their existing tests are rerunning.
On the restack over `b4ad334a5e`, workspace typecheck, ratchets, v1-lift, formatting,
all-target clippy and the host-core/host test-target check passed. The full forge suite passed
438 tests, host wiring passed 73 and the target-peer options test passed. Five helper tests,
57 fake-host/port unit tests and 18 combined picker browser tests passed. A combined Git status
fixture and WebSocket test now exercise template and parent reads in the same frame; contract
generation (six), public forge contracts (six), round trips (44), that focused host test and
contracts TypeScript checking passed.

Restacked onto integration `2786d14097`. On this parent tree, workspace typecheck,
ratchets, v1-lift, host test-target check and strict all-target Clippy passed. The forge,
host-port and host wiring suites passed 438, 116 and 73 tests; the fake-host/forge-port
unit suite passed 57, the picker browser suite passed 9, and the repository-parent helper
suite passed 3. `pnpm check:v1` in the forge helper reports drift in three upstream GitHub
vendor files unchanged by this slice; the repository's `v1-lift.py --check` passes.
