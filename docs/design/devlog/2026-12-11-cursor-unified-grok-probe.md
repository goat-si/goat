# Cursor probe: unified Grok Build notice

## Goal
When `cursor-agent` is the unified Grok Build binary (the same program `grok` runs, by canonical path
or SHA-256), the Cursor provider probe says so plainly instead of the generic "This program is Grok
Build, not the Cursor CLI. Point the Cursor provider at cursor-agent." A standalone Cursor CLI probes
exactly as before.

## Baseline & Audit Evidence
- Baseline `3aa98776fd3` (goat2, 2026-12-11).
- Observed: `crates/goat2-engine-cursor/src/probe.rs` failed every program whose `--version` mentions
  Grok with `GROK_MESSAGE`, which tells a person whose program already is `cursor-agent` to point
  the provider at `cursor-agent`.
- Observed: `crates/goat2-engine-acp/src/agents/grok_probe_diag.rs` already deduplicates
  `grok` / `cursor-agent` / `agent` candidates by canonical path + SHA-256; only the Grok probe
  (`probe_grok.rs`) used it.
- Observed: the web app shows `probe.message` as host text (`apps/web/src/providers/ProviderDetail.tsx`
  repair card, "{name} can't start: {reason}"); probe messages are not i18n keys.

## Decisions
- New `goat2-engine-cursor` module `unified` feeds the resolved Cursor program plus every `grok` on the
  child's PATH, `~/.grok/bin` and `~/.local/bin` into `deduplicate_grok_candidates`; a runtime holding
  both aliases is the unified binary. Nothing found is executed; hashing runs on a blocking thread
  bounded at 5 s (past it the probe keeps `GROK_MESSAGE`).
- The check runs only inside the existing Grok branch of the probe, so a standalone `cursor-agent`
  never reaches it. The state stays `Error`: sessions still refuse a Grok binary (flavor guard).
- New constant `UNIFIED_GROK_MESSAGE`, worded to read after "Cursor can't start:". Host text only, so
  no locale keys were added.
- Windows: a bare program name is not resolved (`resolve_program` is Unix-only) and acp discovery
  looks for `grok` without an extension, so Windows keeps `GROK_MESSAGE`; symlink tests are
  `#[cfg(unix)]`, copy-based tests are cross-platform.
- Not touched: `apps/engine-helper`, `goat2-host-engines` helper registration (EH-2).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/4374fad6` | macmini Opus lead | probe notice + tests | see PR (2026-12-11) |

## Verification Proofs
- RED on the baseline probe: `cargo test -p goat2-engine-cursor --test unified_grok` -> 2 failed (both
  unified cases got `GROK_MESSAGE`), 2 passed (standalone and independent-grok guards).
- GREEN: `cargo test -p goat2-engine-cursor` -> 43 unit + 21 acp + 4 screen_identity + 3 stored_sign_in
  + 1 subagents + 4 unified_grok passed, 0 failed.
- `cargo fmt --all --check`, `cargo clippy -p goat2-engine-cursor -p goat2-engine-acp --all-targets -- -D warnings`,
  `python3 scripts/check-layers.py --manifests` (0 violations), `pnpm check:ratchets`, `pnpm check:parity`
  (0 findings), `pnpm check:i18n` (0 missing), `node scripts/check-discipline.ts` (0 findings): all exit 0.
- NOT RUN: Windows cross-lint (no Windows target installed on the build Mac; toolchains are owner-only).

## Open Gaps
- Windows unified detection (PATHEXT-aware `grok.exe` discovery in `grok_probe_diag`) if a unified
  Windows installer appears.
