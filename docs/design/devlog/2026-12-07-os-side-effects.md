# OS side effects: no OS-level surprises (lane R)

## Goal
Every rule of the kind "GOAT must never surprise the person at the OS level" is written down, checked against the code
and real machines, enforced where a pattern can hold it, and small violations are fixed. Rule set:
[docs/design/os-side-effects.md](../os-side-effects.md).

## Baseline & Audit Evidence
- Baseline `48779df28a` (`goat2`), branch `goat2_os_side_effects`; plan commit `c87d0fe4e3`.
- Four read-only terra (gpt-6.1-terra, xhigh) audits pinned to `c87d0fe4e3`, one per rule family (macOS TCC, folders,
  Keychain and devtools; listeners and Local Network; elevation, quarantine, launch and credentials; focus,
  notifications, sound, sleep, background items and clipboard). Reported; their findings were re-read at the cited lines
  before use. The macOS audit ended partial.
- Observed now: this Mac Studio, `lsof` shows `goat2-pen` on `*:47021` and `goat2-host` on UDP `*:5353`, the rest
  on `127.0.0.1`; application firewall off. Windows PC1 (read-only PowerShell through a GOAT task): `goat2-pen` on
  `[::]:47021`, Defender Firewall Block pairs for `goat2-pen.exe` (4) and `goat2-host.exe` (5).
- Aside research: every session returned `402 Insufficient credits` (one stopped earlier on a prompt-injection flag).
  NOT RUN: Aside research. Aside was not used on Windows (owner instruction).

## Decisions
- One ratchet, `os-side-effect-apis` (`scripts/lib/os-side-effects.ts`), over production Rust, TS/JS (not
  `apps/mobile`), desktop Swift helpers and Pen Go; each existing call site is justified in
  `scripts/lib/os-side-effect-allowlist.ts`, and known violations are `OPEN` entries pointing at backlog items.
- Fixed here: bot banners are silent (they played the OS default sound against the sound setting); the main window
  stops a redirect away from the app instead of opening the default browser.
- Not fixed here (owner decision or larger): Pen direct listener and both mDNS paths (P1 proposal), Cursor Keychain
  probe (P1), git shim / CLT dialog, forge-helper credential env, passkey focus, unknown-type opens (P2), `goat2-pen
  up` service install (P3).

## Verification
- `node --test scripts/lib/os-side-effects.test.ts`: 5 pass.
- `pnpm check:ratchets`: `os-side-effect-apis` 0 / 0, all ratchets pass.
- `apps/web` vitest `src/v1/seam/goat2/notifications.test.ts`: 43 pass; the changed bot assertion failed before the fix.
- `apps/desktop` `node --test src/window/rendererNavigation.test.ts`: 3 pass; the redirect test fails with the old
  behavior restored. `tsc --noEmit -p apps/desktop/tsconfig.json`: clean.
- NOT RUN: Linux desktop checks, clean-machine Gatekeeper/SmartScreen checks, fresh-user macOS TCC sweep, full
  `pnpm -r typecheck` (CI runs it).
