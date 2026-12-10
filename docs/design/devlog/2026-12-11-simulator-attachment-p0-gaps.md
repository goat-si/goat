# 2026-12-11 Simulator ownership and attachment P0 gaps

Base: `origin/goat2` at `97315b2ae3`. Class: C3 (three crates plus the shared composer policy), one PR.
Out of scope: `crates/goat2-host-mcp`, `crates/goat2-host-core`, `crates/goat2-host-forge`,
`crates/goat2-engine-codex/src/{usage,probe}.rs`, `crates/goat2-engine-acp/src/probe/**`, `models*`.

## Plan

### G1. iOS Simulator `booted_by` ownership (`crates/goat2-host-device`)

Finding: `DeviceService::open` (`src/device/service_sessions.rs:466,500`) records a `DeviceBootRecord`
only for Android, `prepare_shutdown_device` (`src/device/service_ops.rs:85-97`) applies `OwnedOnly` only
to Android, and the idle sweeper (`src/device/emulator_idle.rs`) only stops Android emulators. So an
`OwnedOnly` shutdown (agent `shutdown_device`, or a close of a simulator shared with another thread) can
stop a simulator the person booted, and a simulator GOAT booted is never reclaimed.

Change:
- Record `booted_by` for every non-physical boot (iOS Simulator and Android emulator).
- `OwnedOnly` refuses an iOS Simulator that has no `booted_by` record (`unsupported`), as for Android.
- The idle sweeper treats GOAT-booted iOS Simulators like GOAT-booted emulators: candidate only when listed,
  booted, unpaused, same name, unheld; stopped through the hub shutdown (simulator platform).
Tests (RED first): open with boot records an iOS record; an `OwnedOnly` shutdown of a pre-booted
simulator is refused and of a GOAT-booted one succeeds; the sweeper stops a GOAT-booted simulator after the
timeout and never a pre-booted one.

### G2a. macOS `NSIRD_*` temp paths in composer paste (`@goat2/client`, `apps/web`)

Finding: file drops already copy-upload `TemporaryItems/NSIRD_*` files (`classifyLocalDropPath`), but
(1) a pasted or dropped folder becomes an `@` chip with its raw native path (`folderDrop.ts`
`droppedFolderChip`, directory branch of `classifyLocalDropPath` skips the temp check), and (2) a paste
whose text is only the transient temp path(s) next to the pasted file inlines that stale path into the prompt.
Change: the directory branch refuses ephemeral temp folders; folder chips go through it; a paste whose
plain text is only macOS temp paths of the pasted files attaches the files without inlining the paths.

### G2b. Codex `localImage` input (`crates/goat2-engine-codex/src/attachments.rs`)

Finding: `codex_input` reads every native image and sends a base64 `data:` URL, although Codex (same
machine, schema 0.167.0) takes `{"type":"localImage","path":...}`.
Change: native images resolved to an absolute regular file are sent as `UserInput::LocalImage`; an
unresolvable or non-regular file still declines the turn before anything is sent.

### G3. Antigravity PDF `resource_link` (`crates/goat2-engine-acp/src/agents/antigravity_prompt.rs`)

Finding: PDFs are recognised only by an exact `application/pdf` MIME (line 321), so a `.pdf` sent as
`application/octet-stream` drops to path-only; the URI is built from the uncanonicalised path and the bytes
are never checked to be a PDF.
Change: a file is a PDF when its MIME is `application/pdf` (or a generic binary MIME with a `.pdf` name)
and its header holds `%PDF-`; it is sent as `resource_link` with `mimeType: application/pdf` and the
canonical `file://` URI; a missing or unreadable file fails the turn, a non-PDF stays path-only.

## Verification floor

`cargo fmt --check`; `cargo clippy -p goat2-host-device -p goat2-engine-codex -p goat2-engine-acp --all-targets -- -D warnings`;
`cargo test` on the three crates; `pnpm --filter @goat2/client test` and the touched web composer tests;
`pnpm -r typecheck`; `pnpm check:ratchets`; `pnpm check:parity`; `node scripts/check-discipline.ts origin/goat2 HEAD`.
Independent review: Codex `gpt-6.1-terra` (high) until 0 P0/P1.

## Progress

- Plan written; implementation dispatched to three Terra subagents (one per gap area).
- Implemented in four commits: `c164aaecf1` (G1), `1b16bdee2c` (G2a/G2b), `d21ef2ff0c` (G3), `4b0f919364` (review fixes),
  plus the OS side-effect allowlist entry for the idle sweeper's `simctl shutdown` fallback.
- Lead additions to G1: simulator records match by UUID only when pruning stopped devices (same-name simulators),
  physical devices never get a boot record, and the folder chip change was narrowed to `NSIRD_*` folders only
  (network-share folders keep their chips).
- RED proofs: three simulator ownership tests failed on the base (unowned shutdown and shared close succeeded,
  idle kill list empty); the same-name reducer test failed (record pruned); Codex image tests expected the data URL;
  composer tests showed an `NSIRD_*` folder chip and inlined temp-path text; four PDF tests failed (generic and
  `x-pdf` MIME dropped, no signature check, symlinked URI).

## Review R1 (Codex gpt-6.1-terra, high)

- P1 fixed: a boot in flight published a `booted_by` record that outlived a failed boot, so a simulator the person
  booted next could be stopped. Records that stood only for an in-flight boot now end with it (`with_boot_records`);
  open records the booted device on success. Test `simulator_ownership_failed_boot_leaves_no_record` failed before.
- P2 fixed: temp-path paste text is dropped only when each path names a pasted file.
- P2 fixed: a Codex native image must open as a regular file before the turn is sent.
- The idle sweeper's `xcrun simctl shutdown` fallback (hub stopped) is listed in
  `scripts/lib/os-side-effect-allowlist.ts`: it only targets a simulator GOAT booted and simctl still lists.
## Review R2-R5

- R2 P1: an in-flight boot counted as ownership; `is_booted_by_goat` now refuses a device still in
  `booting_devices` (test `simulator_ownership_is_not_claimed_while_the_boot_is_in_flight` failed before).
- R2 P1: a simulator listed stopped right after a successful boot was recorded again; R3/R4 tightened this so the
  post-refresh write happens only while the record written after the boot survives and the simulator is listed
  running, both read under the write lock (test `simulator_ownership_is_not_recorded_when_discovery_lists_it_stopped_after_boot`
  failed before).
- R5: 0 P0/P1.
- Known limitation (R2 P2): when the hub boots a simulator but the follow-up attach fails, open reports a boot failure
  and the simulator keeps no ownership record, so the idle sweeper will not reclaim it.

## Verification (HEAD `dfa0c0f7bb`)

- `cargo test -p goat2-host-device`: 303 passed, 0 failed, 1 ignored.
- `cargo test -p goat2-engine-codex`: all groups passed (unchanged since `4b0f919364`).
- `cargo test -p goat2-engine-acp --no-fail-fast -- --skip timeout_kills_grandchild_process_group`: 31 groups ok, 0 failed.
  That one test also hangs in the full lib suite on the base `97315b2ae3` (where an Antigravity sign-in test also failed);
  it passes alone on both base and branch (4 passed).
- `cargo fmt --check`; `cargo clippy -p goat2-host-device -p goat2-engine-codex -p goat2-engine-acp --all-targets -- -D warnings`;
  `pnpm check:ratchets`; `node scripts/check-discipline.ts <merge-base> HEAD`; `git diff --check`: pass.
- `pnpm -r typecheck`, `pnpm check:parity`, `pnpm check:i18n`: pass at `4b0f919364` (no TypeScript change after it
  except the ratchet allowlist, covered by `check:ratchets`).
- `pnpm --filter @goat2/client` policy tests 8/8 in that file; web composer tests (folderDrop, ComposerPromptEditor) 20/20.
- NOT RUN: a live iOS Simulator boot/idle-stop on a real hub, the `simctl shutdown` fallback against a real simulator,
  a live Codex turn with a `localImage` item, a live Antigravity turn with a PDF, Linux/Windows runs.
