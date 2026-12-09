# R1-L1 security and residual P0 audit

## Goal
Confirm four security and reliability items on `origin/goat2` and fix any still open: the worktree setup-script and `post-checkout` SHA-256 gate, Visualize `live-html` egress, non-interactive forge-helper git, and terminal resize forwarding.

## Baseline & Audit Evidence
Baseline `origin/goat2` `32c2eb4c6e` (2026-12-09).

- Read: setup-script and hook gates are on by default for a new worktree thread (`crates/goat2-host-worktree/src/worktree/setup_script.rs:435` and `:449`, `enforcement_env(..).unwrap_or(true)`; used in `prepare.rs:819` and `:1154`). Restore, PR checkout and agent handoff gate only when `GOAT2_ENFORCE_*_DIGEST=1`, a deliberate choice of #4292 so Git LFS and Husky hooks keep working on surfaces with no approval card. Landed, left as is.
- Read: Visualize uses `GOAT_VIZ_CSP` (`packages/v1/shared/src/htmlRender.ts:664`, `img-src data: blob:`, `default-src 'none'`), the live shell (`apps/web/src/v1/seam/components/chat/liveVisualShell.ts:32`) and the host's `HTML_CSP` (`crates/goat2-host-assets/src/assets/mod.rs:102`). Streaming patches remove `meta[http-equiv]`, `base`, `link`, `iframe`, `object` and `embed`, and the image lightbox takes only `data:image/`. The path `apps/web/src/v1/packages/shared/src/htmlRender.ts` does not exist; `@goat/shared` resolves to `packages/v1/shared`. Landed.
- Read: forge-helper git sets `GIT_TERMINAL_PROMPT=0`, `GCM_INTERACTIVE=never` and empty askpass (`apps/forge-helper/src/host/process.ts:18`), and always calls `child.stdin.end(input.stdin)`. Landed.
- Read, then shown red: `crates/goat2-host-ports/src/terminal/ws.rs` `queue()` sent resizes through the keystroke queue. On a full queue a resize was dropped, typing stopped and the overflow notice appeared; during an overflow episode every resize was dropped. Open, fixed here.

## Decisions
- Resizes skip the overflow stop, which exists because a lost key can change a command line; a resize only sets the grid.
- A resize that meets a full queue is kept as the terminal's latest size (`PendingSizes`), together with the count of inputs queued before it. The input task (`run_input`) applies it only after taking all of those inputs, so it keeps its place in the input order. It goes ahead of that terminal's next input; if it still does not fit, that keystroke counts as an overflow. A `Notify` wakes the task so the size arrives even when nothing more is typed. Sizes parked behind the same input keep their arrival order. Keystroke overflow is unchanged.
- C-Gate round 1 (Codex `xai/grok-4.7` xhigh, REQUEST_CHANGES) found a P1 in the first version, which drained parked sizes whenever the queue looked empty: a size parked between that check and the drain could pass writes queued before it, and `HashMap` drain order was random. The count fixes both. Order between different terminals is not kept, and was not observable before either. The round-1 P3s cover teardown only (a closed queue drops the size) and are accepted as is.
- `crates/goat2-host-core/src` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r1-l1-security-residual-p0` | R1-L1 lane | terminal resize fix and this entry | fix commit `51854ebb55` (2026-12-09) |

## Verification
- Red first: `a_resize_on_a_full_queue_is_kept_and_reaches_the_core_in_order` and `a_resize_while_typing_is_stopped_still_reaches_the_core` failed on the baseline and pass now. `a_parked_resize_reaches_the_core_with_no_further_input` and `a_parked_resize_waits_for_the_input_queued_before_it` fail when `run_input` ignores the queued-before count, and pass with it.
- `cargo test -p goat2-host-ports --lib terminal::ws`: 15 passed. The four new tests (three name patterns) passed 150 of 150 repeated runs at `RUST_TEST_THREADS=4`.
- Existing proofs for the landed items: goat2-host-worktree digest tests (`deferred_setup_refuses_unapproved_then_runs_and_reports_exit` with the variable unset, `create_worktree_verifies_post_checkout_hook_digest_fail_closed`, `corrupt_approval_store_and_hook_digest_verification_fail_closed`, `env_enabled_refuses_unapproved_setup`), goat2-host-assets `html_csp_and_fragment` (11), web `visualizeSecurity` and `liveVisualShell` (31), forge-helper `test/host/process.test.ts` (15).
- Gates: `cargo fmt --all --check`, `cargo check --workspace --all-targets --locked`, `cargo clippy -p goat2-host-ports --all-targets --no-deps -- -D warnings`, `pnpm typecheck`, `pnpm check:ratchets`, `v1-lift --check` (0 problems) and `check-discipline` (0 findings) all pass.
- NOT RUN: workspace-wide clippy (only `goat2-host-ports` changed); macOS and Windows runs; CPU-load flake proof (the new tests start no fake child and arm no deadline).

## Open
None for these four items.
