# Lane goat2_ts_p10_onboarding_flows (Part 10 done conditions 2-4, without an account)

GOAT-managed worktree on the cloud Linux lane VM `cursor` (4 cores), base `goat2` `1c96ae9a9a`. TS first; Rust and Pen
pieces go to Desk B (`thr_68c5b78416de41d1a3cac5eecfc4a484`, macmini) copied to the coordinator. Scope: PRD
`prd-src/part10/index.md` "완료 조건" 2-4 in Tailscale-only (anonymous) mode; account / goat-cloud (5-7), bots and
simulators are out. GOAT 1 reference: `~/Developer/goat` at `916b5ccc1b2` (every v1 `path:line` below is at that
commit, read from git objects).

## What GOAT 1 does (audit)

| Flow | GOAT 1 @ 916b5ccc1b2 |
|---|---|
| Add a second desktop | First run asks for a **pairing link** ("Pairing link", "Pair" / "Pairing...", error text or "Pairing failed.", `apps/web/src/components/onboarding/WelcomeWizard.tsx:568-608`); help: "On a tailnet, run `goat pair --tailscale` instead." (`:647`). Settings' add form takes host + **pairing code**, "Paste a pairing link from a GOAT server on your tailnet to fill both fields." (`apps/web/src/components/settings/ConnectionEnvironmentsSection.tsx:1321,1391,1404`); desktop-managed SSH as the other path (`docs/user/remote-access.md:229+`). |
| Tailnet discovery | None in the UI: `packages/tailscale/src/tailscale.ts:210-235` reads only this machine (`Self`: running, MagicDNS name, tailnet IPv4s, HTTPS cap), never the peer list. |
| Code on both screens (SAS) | None for a desktop join; only Pen's service pairing for clients has one (`apps/pen/internal/session/session.go:93-96`, `daemon/clients.go:428-429`). |
| Tailscale off | No UI line. The CLI says "Could not talk to Tailscale. Is tailscaled running? Try `tailscale status`." (`apps/server/src/cli/pair.ts:110`), separate lines for MagicDNS / HTTPS off (`:124,133`). Phone diagnostic: "Can't reach the hub over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the hub. If it is on, check the hub is awake." (`apps/mobile/src/features/connection/pairingDiagnosticsCopy.ts:21`). |
| Phone by QR | "Scan with the GOAT app on your phone: Connect hub → Scan QR code." (`apps/web/src/i18n/translations/en.json:2661`), QR from LAN / Tailscale HTTPS endpoints (`ConnectionsSettings.tsx:487`); phone: "Invalid QR code", "Pairing code", rejected-code line (`ConnectionsNewRouteScreen.tsx:140,237-255`, `pairingDiagnosticsCopy.ts:26`). |
| Push without an account | Push is off (`packages/shared/src/goatConnect.ts:27-33`); phone settings say "Push notifications and Live Activities are unavailable in the Connect beta" (`apps/mobile/src/features/settings/SettingsNotificationsRouteScreen.tsx:86`) and "Show alerts from paired computers while GOAT is running." (`GoatBotLocalNotificationsSettings.tsx:51`). |
| Direct / relay state, handoff | Fleet marks connected / reconnecting / degraded / not connected / stopped / attention (`apps/web/src/components/fleet/fleetConnection.ts:36-101`), "via Pen" under a machine reached through Pen (`packages/client-runtime/src/state/fleet.ts:572-573`), route words direct / relay (`HubLinkLines.tsx:14-26`); ordered routes that move back to an earlier route (`packages/client-runtime/src/connection/routes.ts:152-180,254-345`). |

## Gaps and verdicts

| # | Done-condition item | GOAT 2 before (`1c96ae9a9a`) | Verdict |
|---|---|---|---|
| 2a | Find the first Mac in the tailnet's device list | No tailnet peer list anywhere: the host reads only this machine's Tailscale state (`crates/goat2-fleet/src/naming.rs` `parse_tailscale_status`, peers' `HostName` only for duplicate names); first-run J2 (`apps/web/src/onboarding/OnboardingJoinPeer.tsx`) has no host behind it; Add a machine lists `~/.ssh/config`, Pen, GOAT and known_hosts hosts (`SshHostSource`) | **HOST GAP** (beyond GOAT 1, which has none): lane goat2_pen_connection_path_join, below |
| 2b | Six-digit code on both screens, the Mac joins | Pen's machine join is an invite token (psk) with no SAS; anonymous invite tokens carry relays only (`pen/internal/daemon/control.go:543-591`, `docs/lanes/goat2_p10_anon_gate.md` "First join bootstrap"); `OnboardingSasVerify.tsx` / `OnboardingFlow.tsx` are not mounted. Joining works today through Add a machine over SSH (host-key review, then Pen invite + join, `goat2_ssh_connect_host_desk2`) and `goat2 connect join <code>` | **PEN + HOST GAP** (GOAT 1 has no SAS either; its equivalent is the pairing link / code): lane goat2_pen_connection_path_join, below. J1-J3 stay unmounted until a host can answer them |
| 2c | Clear error when Tailscale is off | First run J0 says it (`OnboardingIdentity.tsx:106-109`); Add a machine said nothing | **FIXED (slice 1)**: Add a machine says "Tailscale is off on this machine. Turn it on to connect machines over your tailnet." (or "... is not installed ... Install it ...") while the machines have no account and Tailscale is stopped or missing, and reads Tailscale again each time it opens. Choices: the PRD's "Turn on Tailscale, or sign in" names a sign-in that does not exist yet (no `onStartSignIn` is wired; first run's test forbids a sign-in button that cannot work), so no sign-in is offered; first run's "Until then GOAT works on this machine only" is not reused because the same network still connects directly and an anonymous mesh with several members still has the relay today (review r1 P1); GOAT 1 has no UI line (`pair.ts:110` is CLI) |
| 2d | The new machine shows in the fleet | Add a machine over SSH joins it and the fleet feed lists it | PRESENT (walked in `addSecondMac.test.tsx`) |
| 3a | Phone QR with private / Tailscale addresses | QR v2 carries them by default (`b72f0b0658`, `goat2_mobile_direct_tailscale`) | PRESENT (host) |
| 3b | Honest line: no alerts while the app is closed | Pair a device said nothing about an account | **FIXED (slice 1)**: the QR panel says, while the machines have no account, "To pair over Tailscale, open Tailscale on the phone, turn it on, and sign in to the same tailnet as this machine." (an option: the QR also carries private addresses and any relay, review r1 P1) and "Without an account, your phone gets alerts only while GOAT is open on it." (adapted from `pairingDiagnosticsCopy.ts:21`, `GoatBotLocalNotificationsSettings.tsx:51`). The phone itself already says "Show alerts from paired computers while GOAT is running." (GOAT 2 mobile without cloud config shows only that section, `apps/mobile/src/features/settings/SettingsNotificationsRouteScreen.tsx:57-68`) |
| 3c | Phone pairing failure over Tailscale says why | The phone says "Pen pairing failed" / "Pairing failed" (`apps/mobile/src/connection/penPairing.ts:362`, `PairingViewCard.tsx:118`); GOAT 1's Tailscale diagnostic is lifted but shown only on the GOAT 1 URL path (`goat2_mobile_direct_tailscale` row 10) | OPEN (mobile, TS): follow-up slice |
| 4a | Direct by default | Pen's direct listener is on by default, private peers only (`pen/internal/cli/common.go:178-190`); an anonymous mesh with several members still keeps relay uplinks (coordinator decision 2026-12-05, `docs/backlog/P2.md` "Anonymous meshes with several machines still use the relay") | OUT OF SCOPE (owner-gated strict flip) |
| 4b | Visible direct / relay state | Fleet's Connection column and "via relay" landed (`a21087e203d`), but the host never learns the real path: production calls `record_relay_traffic(.., None)` (`crates/goat2-host-mesh/src/pen_links.rs:2885`), `record_connection_path` runs only in tests, so every connected machine reads Direct; `direct_route` is always `None` (`pen_links.rs:3183`). Pen keeps only the last relay a member used (`pen/internal/daemon/daemon.go:858-868`, `""` keeps the last) and reports no live per-member path | **PEN + HOST GAP**: lane goat2_pen_connection_path_join, below. TS slice 2 stops claiming a path the host does not know |
| 4c | Handoff (Wi-Fi change keeps the session over Tailscale) | Pen's path race (`CONTRACT.md:885-887`); not observable in the UI until 4b | Follows 4b |

## Slices

| Slice | What | Tests | Status |
|---|---|---|---|
| 1 | 2c + 3b: Add a machine Tailscale-off line; Pair a device no-account lines (9 locales); FakeHost scenes `serveMachineIdentity` / `setTailscale` / `serveSshConnect` (identity_read, ssh_hosts_list, ssh_connect with host-key review, the joined machine in the fleet feed) | `apps/web/src/fleet/addSecondMac.test.tsx` (home Mac with Tailscale off opens Add a machine, sees the line, turns Tailscale on, the line is gone, connects office-mac through the key review, the fleet lists both; Korean; none with an account): 2 of 3 failed before. `apps/web/src/settings/pairPhoneNoAccount.test.tsx` (Pair a device shows the QR and both lines, the phone scans, its code shows, Accept lists it; German; none with an account): 2 of 3 failed before | in review |

## Host gaps (sent to Desk B and the coordinator; the coordinator moved them to lane goat2_pen_connection_path_join)

1. **Live connection path per machine (4b).** Pen reports, per member, the path of its current session (`direct` with the
   peer address class `lan` / `tailscale`, or `relay` with the relay URL) in `watch.snapshot` / `ls`, cleared when the
   session ends; the host fills `MachineStatus.path` and `direct_route` from it instead of "Direct unless a relay URL
   was recorded" and republishes the fleet when it changes. Then the Fleet column and "via relay" are true and a network
   change shows as the route changing.
2. **Tailnet discovery (2a).** `tailscale status --json` peers that are online, offered where machines are added (an
   `SshHostSource` for tailnet peers in `ssh_hosts_list`, or a dedicated read for J2).
3. **Join with a code on both screens, no relay (2b).** A Pen join handshake over the tailnet (direct listener) whose
   handshake hash gives a six-digit code both machines show (as Pen's service pairing does, `CONTRACT.md:278-279`), the
   existing machine accepting; plus UI-socket commands for it. Prerequisite (a) of the strict anonymous flip in
   `docs/backlog/P2.md`.
