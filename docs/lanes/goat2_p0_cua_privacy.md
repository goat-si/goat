# Lane goat2_p0_cua_privacy

Thread `thr_e9421eb151e74b73b26ca0594b901f90` (macmini). Base `origin/goat2` `18f04601874`. Class C4 (computer use,
permissions): full review. Scope: `goat2-host-cua` desktop/*, `permissions.rs`, `audit_log*`, `goat2-host-screen`,
`goat2-host-speech`, `apps/desktop`. Out of scope: `cua/driver.rs` spawn/socket sites (goat2_spawn_cloexec), apps/web bot files.

Rule per row: prove the defect on GOAT 2 with a failing test, or record N/A with file:line evidence. Every fix is red-first.

## Rows and verdicts

| Row | Source | GOAT 2 finding | Slice | Verdict |
|---|---|---|---|---|
| P0-01.1 TCC grant inheritance | v1 #1208 | Electron starts the host with a plain `spawn` (`apps/desktop/src/hostSupervisor.ts:879`); only the computer use helper disclaims (`apps/desktop/native/computer-use-helper/main.swift:278`). Host, provider CLIs and shells take GOAT 2.app as their responsible process. | S5 | open |
| P0-01.2 Desktop Preview Stop/Private race | v1 #1303 | to audit | S3 | open |
| P0-01.3 microphone identity | v1 #2008 | GOAT 2.app is signed with `audio-input` (`apps/desktop/resources/entitlements.mac.plist:11`); the renderer records (`apps/web/src/v1/seam/goat2/composer/ComposerVoiceControl.tsx:86`), the host only relays PCM. Same inheritance path as P0-01.1. | S5 | open |
| P0-01.7 selectText browser guard | v1 #3935 | GOAT 2 has no browser surface guard at all: `browser_surface_required` exists in contracts (`crates/goat2-contracts/src/screen.rs:69`) but nothing produces it; `bound.rs:33` defers "browser surface" to the input slice. | S2 | open |
| P1-03.6 item 3 approvals, arbitration, private fields | v1 #3720 (14 items) | to audit item by item | S4 | open |
| Backlog P1 CUA audit-log gate failure | `docs/backlog/P1.md:14` | `bounded_generations_keep_newest_records_and_lock_writer` (`crates/goat2-host-cua/src/cua/audit_log_tests.rs:101`) | S1 | open |

## Slices

- S1 audit-log flake: reproduce under load, find the cause, red-first fix or N/A with a 50x proof.
- S2 browser surface guard: port v1 `apps/server/src/screenCode/BrowserAppSurfaceGuard.ts` (origin/dev, with #3935's
  `select_text`) into the `goat2-host-cua` input path, red-first on web content, address bar and select_text.
- S3 preview relay: check GOAT 2's guest input path for the v1 focus-probe window; generation fence checked
  synchronously before `insertText` / `sendInputEvent`.
- S4 #3720 audit: one verdict per item (present, defect fixed, or open because GOAT 1 never built it).
- S5 TCC disclaim: start the host with responsibility disclaimed so neither it nor its children inherit GOAT 2.app's
  grants; needs an owner decision on the default (see Decisions).

## Decisions

(none yet)
