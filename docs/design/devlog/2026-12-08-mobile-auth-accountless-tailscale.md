# Mobile sign-in UX and accountless Tailscale pairing

## Goal

A person on a phone browser who taps "Continue with Google" or "Continue with GitHub" reaches the sign-in page or sees
why not. A person with no GOAT account pairs their phone to a GOAT 2 computer over Tailscale (or the same Wi-Fi), and the
phone keeps reaching it after pairing, without weakening the person-only "Connections on this network" switch
([pen-lan-off.md](../pen-lan-off.md)).

## Baseline & Audit Evidence

Baseline: origin/goat2 `ce998517d2` (2026-12-08). Findings are inferred from reading code at that commit unless marked
observed.

| # | Symptom | Root cause (path:line @ ce998517d2) | Fix |
|---|---|---|---|
| 1 | Mobile web: tapping Google/GitHub does nothing | `apps/web/src/auth/CloudAuthGate.tsx:315-321` calls `openSafeExternalUrl` in `.then()` after the `/api/account/login` fetch; outside the tap, iOS Safari, Android Chrome and WebViews drop the `window.open` (`apps/web/src/v1/seam/localApi.ts:47`), and `.catch(() => {})` hides any failure | the tap reserves a blank tab synchronously, which is pointed at the sign-in URL once the host answers (opener cleared) or closed on failure; the desktop app and embedders keep their IPC opener |
| 2 | Sign-in silently does nothing without a host config | `apps/web/src/auth/cloudAccountClient.ts:531` returns `undefined` when `activeConfig()` is null | throws `CloudSignInUnavailableError`; the gate shows a localized alert |
| 3 | No way to open the page when a tab was blocked | the waiting state's "Open browser again" was a button calling `window.open` (`CloudAuthGate.tsx:628-643`) | a real `<a href target=_blank rel=noopener noreferrer>` (desktop opener when present), labelled "Open sign-in page" with a note when the tab was blocked |
| 4 | GitHub button greyed out | `crates/goat2-host-ws/src/account_http.rs:81-84`: GitHub is enabled only with `GOAT2_OAUTH_GITHUB_ENABLED` on the host; the gate already captions it | none: server-side gate, see prerequisites |
| 5 | Accountless "Pair a device" fails | a fresh install stores LAN off (`crates/goat2-host/src/pen_lan.rs:50-58`), Pen then has no listener, `directCandidates` names no address (`pen/internal/daemon/directaddrs.go:84-88`), a no-account node has no relays (`pen/internal/cli/startconfig.go:37-39`), so `create_invite` returns `NoPath` (`crates/goat2-host-mesh/src/phones.rs:828-881`), shown as an English host refusal | Pair a device on a no-account machine with the switch off shows "Let your phone reach this computer" with "Turn on and pair": the person's click saves `lanConnections: true` (same setting as Settings › Machines), waits for Pen's listener in host_status, then makes the invite |
| 6 | A phone paired during a temporary opening would lose the machine later | phone pairing takes no lease; an Add a machine lease (`crates/goat2-host-kit/src/lan_switch.rs:69-80`) ends after 10 min | the offer keys on the saved setting, not a live lease, so the listener stays open after pairing |
| 7 | Windows accountless pairing fails with the no-path text | Windows is relay only (pen-lan-off rule 3) | the panel says Windows pairs phones through a GOAT account |
| 8 | Mobile Advanced "Address + Code" can never pair a GOAT 2 computer | `ConnectionsNewRouteScreen.tsx:552-558` runs GOAT 1's bootstrap exchange (`packages/v1/client-runtime/src/authorization/remote.ts:132,191` `/oauth/token`, `/api/auth/session`), which goat2-host does not serve (no such route in `crates/`) | a six-digit code or Pen port 47021/47022 is recognised as GOAT 2 and the form points to the QR or link without dialing; one line says which pairing the fields are for |

Checked and left as is: the Tailscale address is in QR v2 whenever Pen listens (`directCandidates` includes
`stableAddrs`, `qr_direct_addrs` puts Tailscale first); Pen's direct listener admits 100.64.0.0/10 and fd7a:115c:a1e0::/48
(`pen/internal/relay/direct.go:250-255`). Native mobile has no GOAT cloud sign-in: `CloudAuthProvider.tsx` is a no-op
and `isGoatConnectEnabled()` is false (`packages/v1/shared/src/goatConnect.ts:6`); no Google/GitHub buttons render
there; PART9 lists the account frame as Part 10 "no frame yet". Provider sign-in (`SettingsProviderAccountsRouteScreen.tsx`)
opens with `Linking.openURL` and shows failures. No GOAT 1 Clerk path was re-enabled.

## Decisions

- The pairing panel asks; it never flips the switch on its own. The click is the person's consent, and the saved setting
  (not a lease) keeps the phone working after pairing (this lane, within pen-lan-off rules 1 and 3).
- Native GOAT 2 cloud sign-in on mobile is not built here: there is no spec, and it needs external configuration first
  (below).

## Prerequisites outside this repo

- GitHub sign-in: the host needs `GOAT2_OAUTH_GITHUB_ENABLED=1` and auth.trygoat.ai must offer GitHub.
- Native mobile cloud sign-in (future): an auth.trygoat.ai redirect URI for the app's scheme (`goat2://` /
  `goat2-dev://`), registered with the auth provider, plus a decision on how the phone holds the session (Part 10).

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat2_fix_mobile_auth_and_tailscale | lane fix_mobile_auth_and_tailscale | web gate, Pair a device, mobile manual form | see origin report |

## Verification Proofs

Observed on `c4eb1a2412` (lidge, Linux), 2026-12-08:

- Red first: the 5 new CloudAuthGate tests failed on the old gate (tab opened after the fetch, no blocked note or link,
  no error without a host); the 5 offer/failure/Windows/i18n tests in `pairPhoneLanOff.test.tsx` failed with the old
  `DevicesSection.tsx` (its 2 "already on" and "signed in" controls passed); the mobile `looksLikeGoat2Pairing` unit test
  and the screen test (form dialed GOAT 1's exchange with a six-digit code) failed before the guard.
- `apps/web: vitest run src/auth src/hosted src/settings` -> 70 files, 540 tests passed.
- `apps/web: pnpm test` -> 5557 passed, 1 failed (`src/threads/threadContextDropWire.test.tsx`), the same failure on base
  `ce998517d2` with this branch stashed.
- `apps/mobile: pnpm test` -> 7878 passed, 29 failed in `GoatBotScreen.events/notes`, `GoatBotTimelineRow.files` and
  `i18n/catalogs` (strings in `MobileBotProfileSheet.tsx`); the same 29 fail on base `ce998517d2`. The two new mobile catalog
  strings pass the catalog check.
- `apps/web: pnpm run typecheck` and `apps/mobile: pnpm run typecheck` -> exit 0.
- `pnpm run check:ratchets` -> exit 0 (CloudAuthGate.tsx kept under 1000 lines by moving the tab logic to
  `signInTab.ts`); `pnpm run check:i18n` -> 0 missing keys; `node scripts/check-discipline.ts` -> 0 findings.

NOT RUN: cargo tests or clippy (no Rust changed); a real iPhone Safari / Android Chrome tap against a live host; a
device pairing over Tailscale with a fresh accountless Dev install; Electron Dev app sign-in.

## Review history

- Round 1 (codex gpt-6.1-terra xhigh, on `c4eb1a2412`): CHANGES. P1: a status without `direct` counted as listening;
  P1: pairing went ahead with the identity unknown, an Add a machine lease live or the setting undecided, so a phone
  could pair over a temporary opening and lose the machine when it closed; P2: Cancel or leaving during the wait still
  made an invite. Fixed red-first: only a reported address counts (`lanConnectionsStore.test.ts`), the offer shows
  unless the identity is known signed in and the saved setting is on, an AbortController stops the wait and cancels a
  late invite (6 new tests, red before).
- Round 2 (same reviewer): CHANGES. P1: after a reconnect the phone list keeps its capacity while host_status is
  still null, so a click could pair with the switch unknown; P2: Pair a device stayed enabled during Turn on and pair.
  Fixed red-first: Pair reads this connection's host_status first (`readLanConnections`; a host without the switch
  answers a status with no `lanConnections`), and one pairing runs at a time (2 new tests, red before).
- Confirmation (same reviewer, on `e2ca787830`; asked because the lane brief requires confirmed approval): APPROVE, no new
  P0/P1. Its P2 (leaving during the status read could still make an undisplayed invite) was fixed forward red-first:
  the status read takes the attempt's abort signal and a late invite is cancelled on the host.

## Open Gaps

- P2: a localized host refusal for a real no-path case (no private or Tailscale address at all) still needs its own
  refusal reason (contract change), as noted in `docs/lanes/goat2_mobile_direct_tailscale.md`.
- P3: Settings › Machines could warn that turning the switch off disconnects phones paired without an account; today
  the relayless reason line covers it only while Pen's advice is "lan".
