# Diff hunk Stage / Revert and the "Remote viewer active" guard

Status: built on branch `goat2_hunk_actions_remote_viewer`, base `goat2` @ `eeb47bb7e7`. Follow-ups to #5109 (Changes panel)
and #5094 (remote and hosted browser live view).

## What changed

1. **Hunk actions.** New client frame `git_apply_patch` {cwd, threadId?, cwdOnlyIntent?, patch, action:
   stage | unstage | revert | reapply, machine?}, routed like `git_init` (thread or cwd-only intent, phone scope,
   remote panels, per-repository lock). The host refuses binary patches and any path that is absolute, has a `..`
   segment or points into `.git/`, runs `git apply --check` and then `git apply` (`--cached` for the index,
   `--reverse` to take a change out) at the repository top level, and answers `patch_does_not_apply` when the file
   moved on. The web Changes panel shows a per-file "N hunks" menu in the sticky file header (adapted
   `DiffPanel.tsx`, one GOAT 2-marked hook) for edited files in Uncommitted, Unstaged and Staged; Revert takes a
   second click and every action offers Undo (the same patch applied the other way). With whitespace changes
   hidden the menu offers "Show whitespace changes" instead, because a hunk patch must match the file exactly.
   The patch builder is pure (`packages/goat2-client/src/shared/hunkPatch.ts`, export `@goat2/client/hunk-patch`).
2. **Remote viewer guard.** Browser control leases now record whether a phone or another machine took them.
   New client frame `live_view_remote_guard` {status | pause | resume | cut} (this machine's UI only; phones are
   `LocalUiOnly`, peer panel streams never match it) and host frame `live_view_remote_changed`. Pause refuses
   remote take, input and navigation with `live_view_paused` (key and mouse up still pass so nothing stays held)
   and returns only after remote operations already past the check have finished (`remote_gate` RwLock). Cut
   revokes only remote leases through the existing revoke path. The pause clears itself when no remote lease,
   ready or pending, is left. `RemoteViewerIndicator` (app root) shows a pill that stays while a remote session
   exists, with Pause/Resume and Cut.

## Review

gpt-6.1-terra (high), two rounds. Round 1: three P1 pause races (queued remote navigation, in-flight remote input,
pending takeover clearing the pause), fixed with the shared `remote_gate` and the "no remote lease left" rule.
Round 2: one P1, `paused` was published before the gate drained; now the refusal flag is set at once and
`paused` is published only after the drain, if no resume, cut or clear came in between (`remote_pause_epoch`).
Each fix has a test that fails with the fix removed.

## Decisions

- The code view's per-hunk slots (annotations, gutter utility) live in the verbatim lifted
  `AnnotatableCodeView.tsx`, so the controls sit in the file header's metadata slot of the adapted `DiffPanel.tsx`.
- Turn, Thread, Branch, Commit and PR scopes compare recorded snapshots, so they get no hunk actions.
- New, deleted, renamed and binary files get no hunk actions.
- Desktop (computer use) live control is not covered by the guard yet: only browser leases are listed.

## Verification (Windows 11, this worktree)

- Rust: `cargo test -p goat2-host-forge --lib apply_patch` 6/6; `cargo test -p goat2-host-screen --lib live_control`
  12/12 (race tests red with the gate and the pending-lease rule disabled, 50/50 green in a loop);
  `cargo test -p goat2-host-ws --lib live_view` 10/10; `cargo check --all-targets` on goat2-contracts,
  goat2-host-{ws,core,peer,ports,forge,screen} clean; contract artifacts regenerated
  (`GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`).
- TS: `@goat2/client` vitest 1256/1256; web vitest for hunkActions, HunkActionsMenu, RemoteViewerIndicator
  (jsdom) and their light/dark browser renders; `pnpm check:i18n`, `pnpm check:parity`.
- NOT RUN: `cargo test -p goat2-contracts --test roundtrip invalid_inputs_are_rejected` fails on the untouched
  base on Windows (`workspace_read_file_long_path` accepted by the schema); not caused by this change.
- NOT RUN: live packaged-app check with a real paired phone and a real peer machine.
