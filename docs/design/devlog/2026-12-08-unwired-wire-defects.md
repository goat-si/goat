# Unwired wire defects (P1/P2)

## Goal

Close four audited defects where a wired surface skipped a guard or advertised behavior it did not have: AX-tree reads that skip privacy admission, PR tools that persist and reuse an unusable thread cwd, `task.cancel` blocking on a child stuck in engine start, and a catalog entry (`thread.unwatch`) that always answered `not_supported`. Each fix lands with a red-first regression test.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `6198134b1d` (2026-12-08). The audit cited line numbers from before the CUA engine and MCP dispatch splits; each claim was re-located on the baseline (inferred from reading code, then confirmed by the red tests):

- CUA-PRIV-AX: `crates/goat2-host-cua/src/cua/engine/observe.rs:77` ran `evaluate_capture_privacy` only `if capture`, and the secure-input watch (line 105) was capture-only, so `get_accessibility_tree` returned tree content with no admission.
- FORGE-CWD-01: `handle_pr_link` stored the raw thread folder (`crates/goat2-host-core/src/mcp/extra_dispatch/pr_links.rs:265,318-337`); `resolve_pr_target` (`pr_action.rs:110-140`) preferred it even with an explicit URL, so the forge refused with "cwd must be an absolute path." (`crates/goat2-host-forge/src/forge/host.rs:2937,2986`); `handle_pr_watch` committed the link before `pr_watch::register`.
- TASK-CANCEL-BLOCK-01: `Command::StopThread` cancelled a pending start first (`crates/goat2-host-core/src/core/commands/execute_2_3.rs:765`); `mcp_task_cancel` (`crates/goat2-host-core/src/core/mcp_ops/decisions_tasks.rs:413`) waited on `Msg::CancelTask` behind `begin_run`.
- CATALOG-MISMATCH-UNWATCH: `crates/goat2-host-mcp-catalog/src/catalog/core_extra.json:208` advertised `thread.unwatch`; `crates/goat2-host-core/src/core/mcp_ops.rs:2026` always returned `not_supported`.

## Decisions

- One isolated implementation lane per defect, each with red-first test/fix commit pairs, integrated by cherry-pick onto one branch; independent per-slice reviews ran as each slice landed, then one full-head review.
- CUA: tree reads share the screenshot privacy verdict before the driver call and again after the read; any privacy refusal of the bound window, before or after the driver read, retires every cached page of that window and records no title; pages carry the title of the read that produced them; helper-reported secure-input turn-ons are latched by a counter. Residual accepted limit: the macOS system flag (`IsSecureEventInputEnabled`) has no notification and is polled every 5 ms, so a system-only flicker shorter than that can be missed (same as the screenshot path).
- FORGE: a link or watch keeps a folder only when it is an absolute path of this host's OS that exists here as a directory (checked through the bounded folder probe), else the host's own credential context (the data folder); explicit-URL reads, watch sweeps (legacy stored folders included, probed up to eight at a time) and UI watches use the same rule. Watch starts are all-or-nothing across `thread-prs.json`, `pr-links.json` and `pr-watches.json`. GitLab reads from the credential context are bound to the URL's host and project and run glab in a private folder with `GIT_CEILING_DIRECTORIES`; any other folder still needs a matching checkout.
- TASK-CANCEL: one host helper stops a start in flight out of band for `task.cancel`, `StopThread`, agent `thread.stop`, peer cancel/stop and the bot tools/capabilities stops. A stop that races a start not yet registered is recorded under the runtime lock that admits starts, so that start registers already stopped and never reaches the engine. The engine interrupt runs detached; its fence is counted per engine session, and the next turn waits off the actor for that session's outstanding interrupts for at most the stop grace; then a session that holds no work is retired (its shutdown runs on a tracked task within the engine shutdown budget, its process group killed past it) and the turn starts on a fresh process the stale interrupt cannot reach, while a session that holds work (open requests, live subagents, queued continuations) is kept and the turn keeps waiting. `stop_session` and sign-in declines are bounded by the same budget. Each stop request holds the reply channel of its own actor message, so only that message's answer retires it and no other caller's stop can disarm it. The deferred actor message keeps the Pool brain deadline (`with_call_deadline`), and `hold: false` is honored once the engine accepted the turn. `core/actor.rs` is untouched; `core/actor/begin_run.rs` reads the stop cause.
- UNWATCH: implemented, not removed. `thread.launch` already keeps a per-launcher completion subscription (`notify_on_completion`); `thread.unwatch` clears it for local launches and records the dispatch in `unwatched_dispatches` for remote ones, in one state write with the launcher's wait settlement, serialized with wake admission by a per-launcher lock. Only the launcher may unwatch; a `task.create` child keeps reporting to its parent.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_wave_d_unwired_p1_fixes_v2` | coordinator | integration of all four slices on `6198134b1d` | see the pull request head |

## Verification Proofs

Observed on the integration branch after merging `origin/goat2` at `025fedd378` (macOS):

- The `origin/goat2` merge ported this branch's changes onto upstream's split of `forge/host.rs`, `mcp/remote_dispatch.rs` and the CUA engine module, and carried a stop taken during the pre-run checkpoint onto the start's second registration with its own cause (`Host::carry_start_stop`).
- Red-first: every slice's test commit failed on the unfixed code (failing assertions recorded by the lanes), and the fix commits turn them green.
- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` on goat2-host-core, goat2-host-cua, goat2-host-forge, goat2-host-engines, goat2-host-mcp-catalog, goat2-engine-api: clean.
- `cargo test -p goat2-host-core --lib`: 1450 passed, 0 failed, 3 ignored. `cargo test -p goat2-host --lib`: 112 passed; `--test core_behaviour`: 299 passed.
- `cargo test -p goat2-host-cua`: 659 passed, 7 ignored (ignored on base too). goat2-host-forge 454, goat2-host-mcp 182, goat2-host-mcp-catalog 8, goat2-engine-api 76 (+ its integration tests): all passed.
- `cargo test -p goat2-host` integration tests `run_stop_and_start_hold` 5, `pr_card_state` 7, `remote_dispatch_pen2` 107, `pen_links_two_hosts` 37; `--lib mcp::extra_dispatch` 2: all passed.
- `apps/forge-helper`: `pnpm typecheck` exit 0; `pnpm test` 231 + 309 passed.
- `python3 scripts/check-layers.py --manifests`: ok. `node scripts/check-discipline.ts 6198134b1d HEAD`: 0 findings. 0 `.dSYM` in `target/debug/deps`.
- Intermittent, unrelated: `goat2-host-cua` `concurrent_unrelated_spawns_never_inherit_overlay_socket_or_pipes` failed once in a full run and passed on 5 isolated and 2 full reruns; the branch does not touch the CUA driver.
- Pre-existing, unrelated: `cargo test -p goat2-host-engines --lib` fails 14 usage-ledger tests (123 passed) both here and in a checkout whose goat2-host-engines is byte-identical to `6198134b1d`.

NOT RUN: Windows and Linux runs of the changed code (incl. the `cfg(windows)` folder cases), a real desktop AX read, real gh/glab reads against GitHub/GitLab, a real two-machine launch, load/flake proofs.

## Open Gaps

- TASK-CANCEL follow-ups: a stop that arrives while the next start waits out a stale interrupt answers after the stop grace (10 s by default) instead of at once; bot archive (`crates/goat2-host-core/src/bot/commands.rs` stop + queue cancels) still waits behind `begin_run`; the actor's own interrupt wait in `await_start_with_stop_watch` can still hold that thread's actor on a stalled driver (actor module, owned elsewhere).
- UNWATCH parity: GOAT 1's `reportsStopped` for a long-unreachable remote host and re-enabling wakes on a later `thread.send` are not implemented; `thread.watch`/`watch_list` stay deferred.
- FORGE: GitLab capability checks are refused from the credential context (no workflow-approval count for such watches); forge-side PR discovery can write `thread-prs.json` outside `pr_watch_lock`.
- CUA: sub-5 ms system-only secure-input flicker (see Decisions).
