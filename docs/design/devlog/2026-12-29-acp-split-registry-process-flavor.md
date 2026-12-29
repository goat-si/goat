# ACP: split `registry/install.rs`, `process.rs` and `flavor.rs`

## Goal
The three files (5,369 lines together) become submodules by responsibility, each production file at most 1,000 lines, with
every import path, message and security check unchanged. Copies of one rule inside these modules are merged.

## Baseline & Audit Evidence
Baseline `goat2` 4bc33b8cce, 2026-12-29.
- Observed: `install.rs` 1,921 lines, `process.rs` 1,823, `flavor.rs` 1,625. No open ACP pull request touched them.
- Observed: `crates/goat2-host/tests/vault_fence_starts.rs:61-62` pins 2 process starts to `process.rs` and 1 to
  `registry/install.rs`.
- Inferred from reading: the spawn and `Launch::child_environment` held the same variable removal rule twice.

## Decisions
- The pinned starts stay in `process.rs` and `registry/install.rs`, with the fence asked first as before.
- `AcpFlavor` stays one trait in `flavor.rs` (937 lines). Rust cannot split a trait block, and supertraits would break every
  agent's impl. A new agent still implements that one trait. Its types are in `flavor/{launch,writes,events,subagents,requests}.rs`.
- Merged, same behaviour: the variable removal rule (`Launch::removes_inherited`), the managed folder rule for npm and uv, the
  receipt command check, the SHA-256 file names, path joining, the install lock with its error, receipt building, the names-only
  Debug output, the approval option rows, and waiting for an exited but unreaped leader (`process::exited_unreaped`).
- One difference in that last merge: a wait interrupted by a signal (EINTR) is retried, where the install copy took it for an exit.
- Not merged: `Launch::child_var_with` matches removed prefixes with their case on Windows, and the removal rule ignores case there.
  Merging would change which PATH a Windows launch searches.
- New tests, green before the split: receipts outside the managed folder are refused by both readers, and an install whose lock
  cannot be opened names the agent.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/acp-split-registry-process-flavor-monoliths` | ACP split lane | the three files and their folders | open pull request, 2026-12-29 |

## Verification Proofs
Split commit a7edde323c, merged with `goat2` 52ab93e2ca as f4268ac1a4. Observed on f4268ac1a4 unless a line says otherwise, macOS arm64.
- `RUST_TEST_THREADS=4 cargo test --locked --no-fail-fast -p goat2-engine-acp -- --skip agents::grok_sign_in::tests::timeout_kills_grandchild_process_group`:
  1,445 passed, 0 failed, 2 ignored. The skipped test alone: 1 passed.
- The same suite without `--skip` never finished here: it hung in that test in 2 of 2 runs on the unsplit code and in 4 of 4 on
  the split (a7edde323c).
- Test names, a7edde323c against 4bc33b8cce: none missing, 2 added (`registry/install/receipt_tests.rs`), and both passed before the split.
- The two timing tests, old and new build alternated, 80 runs each under load: `grok_sign_in` 24 before and 19 after,
  `probe_aside_diagnostics` 41 before and 40 after. In a quiet run of 24 each, all passed on both.
- `cargo clippy --locked --all-targets -p goat2-engine-acp -- -D warnings`: exit 0.
- `cargo test --locked -p goat2-host --test vault_fence_starts`: 1 passed. `--test acp_host_token` (a7edde323c): 1 passed.
- `cargo test --locked -p goat2-host --test acp_registry` (a7edde323c): 36 passed, 2 failed. The two `list_acp_registry_sessions_*` tests
  fail the same way on the commit before the split, 3 of 3 runs, with "A sensitive workspace root requires an exact host acknowledgement".
- `cargo fmt --all -- --check`, `pnpm check:ratchets`, `python3 scripts/check-layers.py --manifests`,
  `node scripts/check-discipline.ts origin/goat2 HEAD`, `scripts/disk-preflight.sh`: exit 0. No `.dSYM`. Largest file of the split: 937 lines.
- Removed lines against added lines: every removed line belongs to a merge listed above, an import or a visibility change.
- Review by another model (Gemini Hydrogen, high) of a7edde323c: PASS, no findings in round 1. It read the code and ran nothing.
- NOT RUN: a Windows build. The `cfg(windows)` code was read, not compiled, here.
- NOT RUN: `cargo test --workspace`.

## Open Gaps
- The two failing `list_acp_registry_sessions_*` host tests above. Next step: the owner of project root validation gives the test's folder
  the acknowledgement or a folder that needs none.
- `agents::antigravity_sign_in::tests::code_login_rejects_huge_no_newline_stdout_boundedly` failed once before and once after the split. It
  allows 3 s for a whole sign-in. Next step: the owner of `agents/*` starts that limit once the child runs.
- `agents::grok_sign_in::tests::timeout_kills_grandchild_process_group` can hang: its 400 ms timeout starts before the child
  proves it started. Next step: wait for the child's pid before arming the timeout (owner of `agents/*`).
- `probe_aside_diagnostics::the_check_outlasts_the_bridges_wait_for_billing` fails now and then on this machine, before and after the
  split. Next step: the owner of `probe_*` finds what real time its moved clock still counts.
- `flavor.rs` has 63 lines of room before the limit. Next step: move groups of hooks into supertraits together with the agents' impls.
