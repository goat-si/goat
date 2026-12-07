# PART_HOT W3 slice 5: the mcp/remote_dispatch.rs and mcp/extra_dispatch.rs splits

## Goal

`crates/goat2-host-core/src/mcp/remote_dispatch.rs` (14,076 lines) and `mcp/extra_dispatch.rs` (10,777) are cut
into topic modules with zero behavior change: both parents under 5,000 lines, every new production module under
950, `rust-file-lines-over-5000` down by exactly 2, `rust-file-lines-over-1000` not up, tracing targets, public
paths and the `cargo test -p goat2-host-core --lib -- --list` names unchanged.

## Baseline & Audit Evidence

- Baseline `f37bb7f11fd` (goat2, 2026-12-08); rebased onto goat2 `665bc8e9610` (#4364 and the W3 slice 3/4 splits landed) before push.
- Observed: open goat2 PRs touching these files (`gh pr list --state open`, files API):
  - #4313 (`62e7bec8d8b`, artifacts P1-C, CONFLICTING) adds lines to `PeerRpcClient` (`remote_dispatch.rs:1667`),
    `open_and_handshake_peer_rpc` (`:1814`), `handle_peer_rpc_body` (`:7373`) and a `#[path]` module right before
    `// --- Completion watchers` (`:12595`). Those blocks, and `handle_deliver_origin_report` just above that insertion
    point, stay in the parent.
  - #4364 (`7ba157f8610`, merge queue) adds one field line to three tests in `extra_dispatch.rs` `mod tests` (`:6125`,
    `:6535`, `:6679`). That module (5,393 lines) cannot stay inline if the parent is to drop under 5,000, so it moves
    whole to `extra_dispatch/tests.rs`. Observed: #4364 landed (`1a31a3aaafe`) before push; the split was regenerated
    from that base, so its three lines are in `extra_dispatch/tests.rs`.
- Inferred: no `super::` in the moved `remote_dispatch.rs` production code; three in moved `extra_dispatch.rs` code
  (`:3407` outbound, `:4605` remote_dispatch, `:4642` ssh_connect) become `crate::mcp::`. No `macro_rules!`,
  `module_path!`, `file!` or `include!`; the one `include_str!` (`remote_dispatch.rs:14038`) stays in the parent.
- Terra (gpt-6.1-terra xhigh) P/A audit, read-only: CHANGES. P1: `ExtraWritePolicy` and `PersistedPrLink` have
  private fields that another topic (`pr_action`) and the tests build; they stay in the parent (the first compile
  showed the same for `PersistedReviewLedger`, kept there too). P2: also check item order, cfg gating and the
  `test-support` build, and say that tracing file/line metadata follows the new files. All applied. Its note that
  AGENTS.md forbids rebasing applies to open PR branches; this branch was rebased before its first push.

## Decisions

Method (the slice-2 pattern, `2026-12-08-part-hot-w3-s2.md`):

- Cuts fall on whole top-level items with their leading docs, attributes and comments (a small Rust lexer finds
  item boundaries). Moved items keep their order inside each new file.
- New files live in `mcp/remote_dispatch/` and `mcp/extra_dispatch/`, declared with a plain `mod x;` at the place the
  code left. Each starts with `//!` topic docs and `use super::*;`. The parent re-exports each child with
  `pub use x::*;` when it holds `pub` items, `pub(crate) use` when it holds `pub(crate)` ones, a private `use`
  otherwise, so `crate::mcp::remote_dispatch::<item>`, the `#[path]` children (`artifact_transfer`,
  `completion_gate`, `pr_search`) and the test modules' `use super::*` keep resolving.
- Moved private items (fns, consts, structs, enums) and private methods of moved inherent `impl` blocks become
  `pub(super)`. `pub`/`pub(crate)` items are unchanged. Structs whose private fields
  other topics or tests use stay in the parent (`DispatchState`, `PersistedState`, `SentLaunch`, `RemoteDispatchService`,
  `PeerWorkspaceBinding` with its `task_local!`, `ExtraWritePolicy`, `PersistedPrLink`, `PersistedReviewLedger`).
- Moved `tracing::` calls get `target: "goat2_host_core::mcp::remote_dispatch"` (or `::extra_dispatch`), the target
  they had, so `GOAT2_LOG` filtering is unchanged. Their `module_path`, file and line metadata follow the new files.
- CI Repo Hygiene reads moved lines as added (`git diff --no-renames`): the 24 moved `#[allow(clippy::...)]` attributes
  got a `// reason: ... (moved unchanged)` comment. No moved test sleeps (the test module moved to `tests.rs`, which the
  discipline check does not treat as a test path, and its lines are unchanged).
- Ratchets: `rust-file-lines-over-5000` 18 -> 16 (the ceiling after #4362 and #4365). `rust-file-lines-over-1000` 243 -> 242
  (`extra_dispatch.rs` drops under 1,000; no new production file over it).
- Test functions outside test modules stay in the parent (`remote_dispatch.rs:3977`, `:14036`,
  `extra_dispatch.rs:3382`); `unit_tests` and the `#[path]` test modules stay where they are declared. Inline
  `mod tests` / `pub mod test_support` of `extra_dispatch.rs` move whole to `extra_dispatch/tests.rs` and
  `extra_dispatch/test_support.rs` (body dedented one level, except lines inside multi-line string literals), so
  module paths and test names are unchanged. `tests.rs` is outside the file-size ratchets.

remote_dispatch.rs line map (baseline lines, items with leading trivia):

| Lines | Destination | Content |
|---|---|---|
| 1-2140 | parent | docs, imports, consts, state types, `SentLaunch`, `impl RemoteDispatchService`, `PeerRpcClient`, `open_and_handshake_peer_rpc` |
| 2141-2386 | `remote_dispatch/peer_rpc.rs` | `rpc_round_trip*`, `send_peer_rpc`, `call_peer_rpc`, `resolve_target_*`, `local_device_id` |
| 2387-2880 | `remote_dispatch/ui_start.rs` | `ui_new_thread_options`, `ui_list_refs`, `ui_start_remote` and helpers |
| 2881-3589 | `remote_dispatch/thread_launch.rs` | `thread_launch` |
| 3590-3974, 4003-4062 | `remote_dispatch/task_create.rs` | `task_create`, `local_task_result`, `options_to_vec`, `check_target_placement_admission` |
| 3975-4002 | parent | test `task_create_v1_shape_preserves_started_and_wait_results` |
| 4063-4530 | `remote_dispatch/remote_launch.rs` | `launch_on_remote_peer` |
| 4531-5141 | `remote_dispatch/remote_control.rs` | `thread_{send,wait,stop,interrupt}_remote`, cancels |
| 5142-5765 | `remote_dispatch/remote_read.rs` | organize/resend/read remote, remote thread context |
| 5766-6107 | `remote_dispatch/remote_list.rs` | `thread_list_remote`, `thread_list_everywhere`, `thread_status` |
| 6108-6631 | `remote_dispatch/origin_report.rs` | `origin_report`, `reserve_report`, `persist_report_step` |
| 6632-7033 | `remote_dispatch/decisions.rs` | remote decisions (incl. its `impl RemoteDispatchService` block) |
| 7034-7370 | `remote_dispatch/peer_entry.rs` | `handle_peer_rpc`, `handle_peer_rpc_ui_*`, `boxed_ui_thread_control`, `handle_peer_rpc_with_access` |
| 7371-8143 | parent | `handle_peer_rpc_body` (#4313) |
| 8144-8740, 8750-8839 | `remote_dispatch/peer_ui.rs` | peer-side UI start, side chat, OpenCodex/fleet RPCs, peer workspace checks |
| 8741-8749 | parent | `PEER_WORKSPACE_BINDING` task-local and `PeerWorkspaceBinding` |
| 8840-9424 | `remote_dispatch/ui_control.rs` | `ui_thread_control`, remote assets |
| 9425-9994 | `remote_dispatch/ui_panel.rs` | thread panel, remote settings/projects/provider flows |
| 9995-10848 | `remote_dispatch/peer_launch.rs` | `handle_remote_launch`, `execute_remote_launch` and helpers |
| 10849-11368 | `remote_dispatch/peer_auth.rs` | peer authorization, agent files, attachment prepare |
| 11369-11910 | `remote_dispatch/peer_send.rs` | peer organize/resend/send, organize receipts |
| 11911-12330 | `remote_dispatch/peer_thread_ops.rs` | peer read/wait/status/stop/cancel/interrupt |
| 12331-12606 | parent | `handle_deliver_origin_report` (#4313 context), `artifact_transfer`/`completion_gate` modules |
| 12607-13386 | `remote_dispatch/completion.rs` | completion watchers and wakes, caller fences, `status_json` |
| 13387-14076 | parent | `unit_tests`, `#[path]` test modules, `unoffered_model` and its test |

extra_dispatch.rs line map:

| Lines | Destination | Content |
|---|---|---|
| 1-159 | parent | imports, consts, `pr_search`, `handle_host_boxed`, `handle_host`, `ExtraWritePolicy` |
| 160-804 | `extra_dispatch/write_policy.rs` | extra-write approval policy and authorization |
| 805-938 | parent | shared helpers (`file_lock`, `atomic_write_json`, `invalid_params`, ... `forge_error_to_surface`) |
| 939-1057, 1067-1704 | `extra_dispatch/pr_links.rs` | PR URL parsing, link store, `pull_request.{link,list,watch,unwatch}` |
| 1058-1066 | parent | `PersistedPrLink` |
| 1705-2147 | `extra_dispatch/pr_action.rs` | PR detail and actions |
| 2148-2160 | parent | `PersistedReviewLedger` |
| 2161-2724 | `extra_dispatch/review_findings.rs` | review findings ledger, record/export |
| 2725-3268 | `extra_dispatch/cua_approvals.rs` | computer-use app approvals |
| 3269-3379, 3428-3586 | `extra_dispatch/html_preview.rs` | `html.preview` |
| 3380-3427 | parent | test `html_preview_budget_keeps_metadata_with_large_diagnostics` |
| 3587-4310 | `extra_dispatch/computer_use.rs` | `computer_use.{request,foreground,update}` |
| 4311-4565 | `extra_dispatch/queue.rs` | `queue.*` |
| 4566-4809 | `extra_dispatch/ssh.rs` | `ssh.*` |
| 4810-5003 | `extra_dispatch/remote_update.rs` | `remote_update.*` |
| 5004-5375 | `extra_dispatch/test_support.rs` | `pub mod test_support` body |
| 5376-10769 (10772 after #4364) | `extra_dispatch/tests.rs` | `mod tests` body |
| 10770-10777 | parent | `#[path]` test modules |

Result: `remote_dispatch.rs` 3,973 lines, `extra_dispatch.rs` 412; largest new production file
`remote_dispatch/peer_launch.rs` 859 (then `completion.rs` 791, `pr_links.rs` 764); `extra_dispatch/tests.rs` 5,354.

Verification of the move: an independent token check (a scratch script, not committed) splits the old and new files into top-level items, undoes only
the listed edits (`pub(super)`, added `target:`, `super::` -> `crate::mcp::`, added `// reason:` comments, module
wrappers) and rustfmt's trailing commas, and requires the multisets of items to be equal token for token (comments
included) with the order kept inside each file, and all string literals byte for byte. rustfmt made one more change:
it dropped the braces of a one-expression closure body in `extra_dispatch/tests.rs` (`|tx| { Msg::Input(input, tx) }`).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r3_mcp_dispatch_split` | R3-MCP-DISPATCH-SPLIT | this slice | see PR (2026-12-08) |

## Verification Proofs

On this commit, rebased onto goat2 `665bc8e9610` (observed; #4365 changed no goat2-host-core file):

- Token check: `remote_dispatch` 246/246 items, 104 `pub(super)`, 12 targets, 12 reason comments; `extra_dispatch`
  138/138 items, 88 `pub(super)`, 2 `crate::mcp::` paths, 12 reason comments, 2 file modules; string literals equal
  (1,311 and 2,412); RESULT OK for both.
- `cargo test -p goat2-host-core --lib -- --list` -> 1,320 tests at `1a31a3aaafe` (= `665bc8e9610` for this crate) and 1,320 on this commit, the sorted
  name lists identical (also identical at `f37bb7f11fd` before the rebase).
- `cargo test -p goat2-host-core --lib` -> 1,317 passed, 0 failed, 3 ignored.
- `cargo check -p goat2-host-core` and `--features test-support` -> no warnings or errors.
- `cargo check --workspace --tests --locked` -> no warnings or errors.
- `cargo clippy -p goat2-host-core --tests --no-deps -- -D warnings` -> clean.
- `cargo fmt --all --check` -> ok.
- `pnpm check:ratchets` -> pass (`rust-file-lines-over-5000` 16/16, `rust-file-lines-over-1000` 242/250);
  `node --test scripts/lib/ratchets.test.ts` -> 11 passed.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `python3 scripts/check-layers.py --manifests` -> ok, 49 crates.

NOT RUN: full `cargo test --workspace` (only goat2-host-core code moved; the workspace compiles with tests); Windows and
macOS checks (no `cfg(windows)` or `cfg(target_os)` logic changed).

Review: Terra (gpt-6.1-terra xhigh) round 1 APPROVE on `c0aa30b054b` (the same split on `f37bb7f11fd`), no P0/P1; one
P2 (this entry still said pending and claimed the task-local moved), fixed here.

## Open Gaps

1. #4313 (artifacts P1-C) still edits `remote_dispatch.rs`; its blocks stayed in the parent, so its merge of goat2
   should only meet context changes near `// --- Completion watchers`, where `handle_deliver_origin_report` also stayed.
2. `extra_dispatch/tests.rs` is 5,354 lines; it is outside the size ratchets, and cutting it would rename tests.
