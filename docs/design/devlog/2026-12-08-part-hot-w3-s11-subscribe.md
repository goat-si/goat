# PART_HOT W3 slice 11: the goat2-contracts subscribe.rs split

## Goal

`crates/goat2-contracts/src/subscribe.rs` (14,177 lines, the largest production Rust file left) is cut into topic
modules under `crates/goat2-contracts/src/subscribe/` with zero semantic change: the parent under 5,000 lines,
every new production module under 950, `rust-file-lines-over-5000` down by exactly 1,
`rust-file-lines-over-1000` not up, every public path (`goat2_contracts::subscribe::*`, `goat2_contracts::*`)
kept, the generated TypeScript and JSON Schema in `packages/contracts-rs/` byte for byte unchanged and the
`cargo test -p goat2-contracts -- --list` names unchanged.

## Baseline & Audit Evidence

- Baseline `b8e877235e7` (goat2, 2026-12-08, W3 slice 7 #4398 on top); moved onto goat2 `a69162f1b13` before delivery. W3 slices 10 (#4399), 9 (#4402) and 8 (#4403) set the 5000-line ceiling to 4;
  #4400 changed only `screen_run.rs` in `goat2-contracts`; #4395 added 9 lines to `ClientFrame::UpdateSettings`
  (`pull_request_watch_policy`, `subscribe.rs:1809-1817` there), which this commit carries into
  `client_frame_settings_projects.rs` (now 720 lines). Line numbers below are those of `b8e877235e7`; from
  `26654285833` on everything after line 1808 sits 9 lines later.
- Observed: nothing reads `subscribe.rs` by path. `rg 'subscribe\.rs|goat2-contracts/src' apps scripts crates packages`
  finds only comments and docs (`docs/lanes/*`, `PROVENANCE.md`, code comments citing it); no `include_str!`,
  seam-contract scan or script opens it. The seam suites scan host crates, not `goat2-contracts`.
- Observed: the file has one item no ordinary split can move: `pub enum ClientFrame` spans baseline lines 529-7672
  (7,144 lines, 312 variants). Rust cannot spread one enum body over files, and `include!` is not accepted in
  variant position. Turning variants into newtype structs would change the generated TS and JSON Schema and every
  `ClientFrame::X { .. }` pattern in the workspace, so it is out.
- Observed: `$` occurs in the enum only inside string literals (schemars regex patterns, baseline 2918, 3600-3634,
  3699, 4297, 4361), so the variants can sit verbatim inside a `macro_rules!` transcriber.
- Observed: `closed_frame!` (baseline 11203) is used from 11252 to 13576, so it must be in textual scope of every
  helper module. Four `pub(crate)` helpers are used elsewhere in the crate by `crate::subscribe::` path:
  `client_frame_id` (`peer.rs:114`), `present_client_frame_id` (`log.rs:278`), `closed_optional_machine_ref` and
  `ClosedMachineRef` (`mcp_ops.rs:98,101`); `pub fn valid_pr_url` is used as `goat2_contracts::valid_pr_url`
  (`goat2-host-core/src/core/pr_watch.rs:723`, `commands/execute_10_16.rs:532`).
- Observed on the baseline: `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts` passes and leaves `git status`
  clean, so a zero diff after the split is meaningful.

## Decisions

- `ClientFrame` is assembled by a chain of ten `macro_rules!` parts, `subscribe/client_frame_<topic>.rs`. Part
  `k` takes the variants collected so far (`$($variants:tt)*`), appends its own variants verbatim (indented 8 more
  columns) and calls part `k+1`; the last part calls `client_frame_enum!`, defined in `subscribe.rs`, which emits
  the original doc comment, `#[derive]`/`#[serde]` attributes and `pub enum ClientFrame { .. }`. The parent declares
  the parts with `#[macro_use] mod client_frame_<topic>;` and invokes `client_frame_machines! {}` where the enum was.
  The derives (serde, ts-rs, schemars) see the same token stream as before (`///` becomes the same `#[doc]`
  attribute inside a transcriber), and every path in the variants, including `deserialize_with = "..."` strings,
  resolves in `subscribe`, where the expansion lands. Tradeoff: rustfmt does not format macro bodies, so the
  variants are held in shape by review, not by `cargo fmt --check` (the slice 3 `include!` tradeoff).
- `impl ClientFrame` (`client_request_id`, baseline 7674-8317) moves whole to `subscribe/client_frame_impl.rs`
  (`use super::*;`); its one method is already `pub`.
- The variant-level decoders (baseline 11135-13829) move into five topic files: `closed_frames.rs`,
  `closed_projects_threads.rs`, `closed_git.rs`, `closed_forge.rs`, `closed_workspace.rs`. Top-level private
  items there become `pub(super)`; the parent imports them with `use closed_<topic>::*;` (private, so nothing new
  reaches `lib.rs`'s `pub use subscribe::*`) and re-exports the four `pub(crate)` helpers with
  `pub(crate) use closed_frames::{..}` and `valid_pr_url` with `pub use`, so every old path still resolves.
- The nine `#[allow(clippy::..)]` attributes that move with their items, and the parent's `HostFrame` one (which the
  diff shows as added), get a `// discipline-allow: suppression-reason <reason>` line above them, as
  `scripts/check-discipline.ts` asks of added suppressions; the attributes themselves are unchanged.
- `closed_frame!` stays in the parent, right before the helper `mod` lines, so textual scope reaches all five
  files; its generated function becomes `pub(super) fn` (the only edited line of moved logic).
- Unchanged in the parent: imports, cursors and the small types before the enum, `StartMode` .. `CommandValue` ..
  `HostFrame` (baseline 8318-11133), `impl HostFrame`, `ChatAttachmentInput`, the `known_*` macros,
  `InboxUnreadable`, `mod link_pr_url_tests` (test path unchanged) and the PR workflow types. `subscribe_pr.rs` and
  `subscribe_pr_write.rs` keep their `#[path]` modules.
- Ratchets: `rust-file-lines-over-5000` down by 1 at the rebased base; `rust-file-lines-over-1000` unchanged (the
  parent stays over 1,000; no new file reaches it).

| Baseline lines | Destination | Content |
|---|---|---|
| 1-510 | parent | module docs, imports, cursors, inbox and attention types, `ForkWorktreeOptions` |
| 511-529 | parent, `client_frame_enum!` | `ClientFrame` doc comment, derives, serde attributes |
| 530-1120 | `client_frame_machines.rs` | remote machines, fleet, phones, artifacts, storage cleanup, worktrees, live view |
| 1121-1821 | `client_frame_settings_projects.rs` | usage, client settings, keybindings, projects, host settings |
| 1822-2698 | `client_frame_providers_bots.rs` | MCP servers, skills, secrets, bots, turn items, assets, providers |
| 2699-3522 | `client_frame_threads_git.rs` | card and thread subscriptions, VCS reads, terminals, refs, git actions |
| 3523-4179 | `client_frame_forge_search.rs` | forge providers, PR reads, VCS subscriptions, thread search, terminal input |
| 4180-5020 | `client_frame_workspace_turns.rs` | workspace files, input, fork, merge back, start and stop |
| 5021-5701 | `client_frame_thread_lifecycle.rs` | requests, retry, settle, snooze, pins, deletion, trust, computer use, phones |
| 5702-6390 | `client_frame_thread_edits_memory.rs` | thread edits, queue, bots, desktop screen relay, memory |
| 6391-6828 | `client_frame_remote_access.rs` | scheduled tasks, SSH, tailnet, code join, identity, fleet update, dev import |
| 6829-7671 | `client_frame_pull_request_writes.rs` | PR writes, workflow runs, diffs, candidates |
| 7674-8317 | `client_frame_impl.rs` | `impl ClientFrame` |
| 8318-11134 | parent | `StartMode` .. `CommandValue` .. `HostFrame` |
| 11135-11200, 11215-11920 | `closed_frames.rs` | id/cwd/fork field decoders, `ClosedMachineRef`, machine to device closed decoders |
| 11201-11214 | parent | `closed_frame!` |
| 11921-12250 | `closed_projects_threads.rs` | `UniqueObject`, project, thread lifecycle, bot, asset decoders, `list_refs` |
| 12251-12843 | `closed_git.rs` | VCS read and git action decoders |
| 12844-13513 | `closed_forge.rs` | forge provider, pull request, VCS subscription and upstream refresh decoders, `valid_pr_url` |
| 13514-13829 | `closed_workspace.rs` | workspace file, browse and search decoders, `valid_snooze_timestamp` |
| 13831-14177 | parent | `impl HostFrame` .. PR workflow types |

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r3_w3_s11_subscribe_split` | R3-W3-S11-SUBSCRIBE | this slice | PR #4406: slice commit `f3baddd4606` on goat2 `a69162f1b13`, then two merges of goat2 (2026-12-08) |

## Verification Proofs

Code review: Terra (gpt-6.1-terra xhigh) round 1 APPROVE on the slice commit, no P0/P1; its P3 (two module headers missed some contents) is fixed in the same commit.

Plan audit: Terra (gpt-6.1-terra xhigh), read-only, APPROVE, no P0/P1. P2: the moved `valid_pr_url` keeps its paths
through re-exports, but rustdoc source links, compiler diagnostic locations and `type_name_of_val`-style reflection
now name `subscribe::closed_forge`; recorded under Open Gaps (no caller depends on the defining module). P3: record
the rust-analyzer tradeoffs too; done under Open Gaps.

On goat2 `26654285833` (#4395) + this slice, Linux (after the rebase onto `a69162f1b13`, W3 slice 8 #4403, which
changes only `goat2-host-core` and `scripts/ratchets.json`, the ratchet, workspace check and discipline lines were run again
there):

- Reconstruction check (scratch script, not committed): reads only the new files and `git show HEAD:` of the old
  one, follows the macro chain from the parent's invocation, undoes the listed edits (`pub(super)`, the macro
  wrappers and 8-column indent, `mod`/`use` lines, `//!` headers) and rebuilds the old file. The enum's doc,
  attributes and 312 variants are byte for byte equal (7,170 lines in 10 parts); the whole file is equal token for
  token including comments (86,776/86,776, ignoring rustfmt's trailing commas and the added `discipline-allow` lines). A copy with two helper files swapped
  reports DIFF, so it catches reordering.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts` -> 686 passed, 0 failed, 0 ignored; afterwards
  `git status --short -- packages/contracts-rs/` is empty (TS types and JSON Schema byte for byte unchanged). The same
  run on the baseline also left the tree clean.
- `cargo test -p goat2-contracts -- --list`, sorted: 943 lines. Against the 938-line list of `b8e877235e7` the only
  differences are the three tests #4395 added in `tests/pr_watch_policy.rs` and that test binary's summary lines;
  before #4395 landed the two lists were `cmp` equal.
- `cargo check --workspace --tests --locked` -> exit 0, no warnings or errors.
- `cargo clippy -p goat2-contracts --tests --no-deps -- -D warnings` -> exit 0.
- `cargo fmt --all --check` -> exit 0 (rustfmt rewrapped six helper signatures that `pub(super)` made too long,
  and sorted one `use` list; the variant parts are macro bodies it leaves alone).
- `pnpm --filter @goat2/web typecheck` -> exit 0.
- `pnpm check:ratchets` -> pass: `rust-file-lines-over-5000` 3/3 (ceiling 4 -> 3; 0/0 after the merges below), `rust-file-lines-over-1000`
  242/250 unchanged by this slice.
- `node scripts/check-discipline.ts origin/goat2` (it reads the committed `HEAD`) -> 0 findings. Before the
  `discipline-allow` lines it reported the 10 `#[allow(clippy::..)]` attributes the diff shows as added.
- `python3 scripts/check-layers.py --manifests` -> ok, 49 crates, 0 layer violations.
- Sizes: `subscribe.rs` 3,755 lines; largest child `client_frame_providers_bots.rs` 887, then
  `client_frame_pull_request_writes.rs` 853 and `client_frame_workspace_turns.rs` 851; smallest `closed_workspace.rs` 322.

After PR #4406 opened, goat2 moved twice and the branch took two merges (no rebase):

- `da51e5417f8` merges goat2 `9dbed6121c8`. #4404 (remote computer use) changed `subscribe.rs` (a `machine` field on
  three `ClientFrame` variants and their closed decoders, `remote_computer_use` on `HostFrame`), so the split was
  regenerated from goat2's `subscribe.rs` by an anchor-based version of the split script (cuts found by variant
  names and item headers instead of line numbers). Run on the previous original, that script plus rustfmt
  reproduces all 17 files of `f3baddd4606` byte for byte. On the merge: reconstruction check enum byte equal (7,201
  lines), tokens 87,025/87,025; BLESS 686 passed with `packages/contracts-rs` equal to goat2's; `cargo check
  --workspace --tests --locked`, clippy, fmt, web typecheck, ratchets, discipline and layers all pass. Parent 3,761
  lines, largest child still 887.
- `305024831e6` merges goat2 `124cbe6f249` (#4405, W3 slice 12, which lowered the ceiling to 1 and changes nothing
  in `goat2-contracts`) and sets `rust-file-lines-over-5000` to 0: no production Rust file over 5,000 lines is left.

NOT RUN: full `cargo test --workspace` (only `goat2-contracts` changed, its tests pass and the workspace compiles
with tests); macOS and Windows builds (no `cfg` logic changed).

## Open Gaps

1. rustfmt does not format the variant parts (macro bodies), so their layout is held by review; `cargo fmt --check`
   will not flag a misformatted variant there.
2. rust-analyzer resolves the variants through the macro expansion: go-to-definition lands in the macro part,
   and rename of a variant or field from the editor may not reach the macro body. Compiler errors in a variant point
   into its part file.
3. Rustdoc source links, diagnostic locations and reflection of the moved functions (`valid_pr_url` and the
   `pub(crate)` helpers) now name `subscribe::closed_*`; every old path still resolves through re-exports.

---

## 2026-12-08 (R15 continuation): splitting the remaining `subscribe.rs` parent below 1,000 lines

### Goal

Bring `crates/goat2-contracts/src/subscribe.rs` (3,945 lines on `origin/goat2` `c31eb00a894`) cleanly under 1,000 lines into cohesive topic submodules under `crates/goat2-contracts/src/subscribe/` with zero behavior, wire/JSON/schema, public API, or test-list changes, dropping `rust-file-lines-over-1000` by 1 without modifying `scripts/ratchets.json` ceilings.

### Baseline & Audit Evidence

- Baseline: `origin/goat2` `c31eb00a894` (2026-12-08).
- Observed: `crates/goat2-contracts/src/subscribe.rs` was 3,945 lines; baseline `cargo test -p goat2-contracts -- --list` had 697 tests; `pnpm run check:ratchets` reported `rust-file-lines-over-1000: 244 / 244`.
- Observed: `CommandValue` (1,095 lines, 0 `$` tokens) and `HostFrame` (1,654 lines, `$` only in doc comments and schemars regex string literals) match the macro-chain constraints already proven for `ClientFrame`.
- Observed: `remote_list` (used by `HostFrame::CardsCaughtUp`) needs `pub(super) mod remote_list` with `pub(in crate::subscribe)` functions and `pub(super) trait ByNode` in `subscribe/cursors.rs`, imported privately in `subscribe.rs`.
- Observed: `ThreadDeleteReceipt` carries `#[ts(export)]`, which generates a `#[test] fn export_bindings_threaddeletereceipt` in the defining module; keeping `ThreadDeleteReceipt` in `subscribe.rs` preserves the exact 697-test list path (`subscribe::export_bindings_threaddeletereceipt`).
- Observed: `start_project_id` is a `ClientFrame` field deserializer (`client_frame_workspace_turns.rs:688`), so it stays in `subscribe.rs` alongside `known_attachments` / `workspace_strategy_input`.

### Decisions

Split `subscribe.rs` into a 463-line parent plus 7 new submodules (all 331–661 lines):

| File | Lines | Content |
| --- | ---: | --- |
| `crates/goat2-contracts/src/subscribe.rs` | 463 | parent docs, imports, re-exports, `ClientFrame`/`CommandValue`/`HostFrame` assembly macros, `ThreadDeleteReceipt`, `closed_frame!`, `impl HostFrame`, `ChatAttachmentInput`, `known_*` decoders, `InboxUnreadable`, `mod link_pr_url_tests` |
| `crates/goat2-contracts/src/subscribe/cursors.rs` | 471 | `ContentStreamKind`, thread/inherited-history/card cursors, `InboxPart`, `AttentionGap`, `RemoteCardsTruncated`, `ByNode`, `omitted`, `remote_list`, `ResetReason`, `MachineInterest`, `ThreadLocationOutcome`, `BrowserTabOwner`, `ThreadLocation`, `ForkWorktreeOptions` |
| `crates/goat2-contracts/src/subscribe/command_types.rs` | 331 | `StartMode`, `MachineNewThreadOptions`, `StopHeldTurnOutcome`, `StorageMeasurement*`, `HandoffTakeOverResult`, `AgentSurfaceErrorCode`, `CommandError`, `PhonePushTarget`, PR workflow/deployment/viewed-file payloads |
| `crates/goat2-contracts/src/subscribe/command_value_core.rs` | 602 | `CommandValue` fields part 1 of 2 (`artifact_list` .. `goal_control`) |
| `crates/goat2-contracts/src/subscribe/command_value_ops.rs` | 513 | `CommandValue` fields part 2 of 2 (`memory_files` .. `issue_write`) |
| `crates/goat2-contracts/src/subscribe/host_frame_status.rs` | 632 | `HostFrame` variants part 1 of 3 (`ProjectClones` .. `PhonePairingEnded`) |
| `crates/goat2-contracts/src/subscribe/host_frame_cards_threads.rs` | 661 | `HostFrame` variants part 2 of 3 (`Projects` .. `Page`) |
| `crates/goat2-contracts/src/subscribe/host_frame_vcs_runtime.rs` | 379 | `HostFrame` variants part 3 of 3 (`VcsCommits` .. `LiveViewControlChanged`) |

### Verification Proofs (R15)

- Slice commit: `bbd9aff7e40` on `goat2_r15_split_contracts_subscribe` (base `origin/goat2` `c31eb00a894`).
- Independent code review: Terra (`gpt-6.1-terra`, `xhigh`) Round 1 **APPROVE**, 0 findings (P0/P1/P2/P3 none) on `bbd9aff7e40`.
- Reconstruction check: `CommandValue` (1,091 lines) and `HostFrame` (1,640 lines) macro bodies match `origin/goat2:crates/goat2-contracts/src/subscribe.rs` byte-for-byte.
- `cargo fmt --check` -> exit 0.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts` -> 697 passed, 0 failed, 0 ignored; `packages/contracts-rs/` has zero diff.
- `cargo test -p goat2-contracts -- --list` sorted diff vs baseline -> 697 vs 697, 0 lines changed.
- `cargo clippy -p goat2-contracts -p goat2-host --all-targets -- -D warnings` -> exit 0.
- `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" cargo doc -p goat2-contracts --no-deps` -> exit 0 (0 broken intra-doc links).
- `pnpm run check:ratchets` -> pass; `rust-file-lines-over-1000` dropped `244 -> 243 / 244` (`scripts/ratchets.json` untouched).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `.dSYM` count under `target/debug/deps/` -> 0.
- NOT RUN: full `cargo test --workspace` and Windows/Linux cross-OS builds (pure structural refactor scoped to `goat2-contracts`, zero `cfg` changes, `goat2-host` clippy all-targets green).
