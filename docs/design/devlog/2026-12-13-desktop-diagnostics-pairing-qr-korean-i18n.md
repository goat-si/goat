# Desktop startup diagnostics, pairing QR and Korean i18n bundle

## Goal

One Ready PR on goat2 that closes eight E2E issues: #5619, #5624, #5631, #5639 (desktop startup and
diagnostics), #5622, #5642 (pairing QR) and #5620, #5632 (Korean shell text). Each fix carries a
regression test that fails on the base and passes with the fix; nine-locale web i18n stays at 0 missing.

Loop spec: archetype satisfy-spec, one work-phase (wp1). Trigger: coordinator brief 2026-12-13.
Non-goals: no apps/mobile change (no ci:mobile), no migration of host data, no crash upload or consent
service, no merge (coordinator merges). Verifier: the gates in "Verification plan" below, each run on the
final head. Stop: Ready PR with every affected CI job green on the exact head, origin.report sent.
Memory: this entry. Terminal outcomes: DONE, BLOCKED (same external blocker three turns), UNSAFE (would
need apps/mobile or a data migration), NEEDS_HUMAN (merge). Escalate: anything that would change a
persisted format or need a mobile change. Resource bounds: none stated; host limits apply.
Class: C4 (additive public wire frame, startup and crash paths, diagnostics redaction).

## Baseline and audit evidence

Baseline origin/goat2 a08afd3be7 (2026-12-13). All eight issues re-read in full; every root cause below
was checked on this commit.

| Issue | Root cause on a08afd3be7 (inferred from code unless marked observed) |
|---|---|
| #5632 | Observed: apps/web/src/cua/cuaCopy.ts:266-269 useCuaCopy calls useWebLocale() and drops the value, so React Compiler memoizes getCuaCopy(locale) on locale only. A probe rendering useCuaCopy() with a cold ko catalog showed "Show agent cursor" before and after the catalog loaded in the unit-compiled project, and Korean in the plain project. ComputerUseSettingsPage.tsx:602 passes no locale. |
| #5620 | Literals: components/sidebar/HistoryNavigationButtons.tsx:25, components/chat/ComposerAttachAction.tsx:44,50, host/followUpMode.ts:14-24 (labels and title), components/goatBot/goatBotPaletteItems.tsx:37,72. Host default purpose crates/goat2-host-core/src/bot/registry.rs:894 "Your main bot", shown verbatim by bot-home/BotEmptyState.tsx:75 and other purpose display sites. |
| #5622 | settings/DevicesSection.tsx:339-353 passes invite.qr only to the QR SVG. |
| #5642 | crates/goat2-host-mesh/src/phones.rs:1255-1279 replaces the live invite and ends its pairings only; no event names the invite. DevicesSection.tsx:169-171 drops a QR only on scan, pairing end or local expiry. |
| #5619 | onboarding/WelcomePopup.tsx:111-118 and 126-128 reduce writeWelcomeSettings' error text to setError(true); line 141 shows welcome.flow.saveError. bot/attention.rs:494-506 retries a failed ui-state.json write every 500 ms and warns every time. |
| #5624 | crates/goat2-host-kit/src/net.rs:126-128 formats AddrInUse as text; apps/desktop/src/app/hostEndpoint.ts:45-46 forwards it as reason; app/workspaceParts.tsx:61-74 prints it raw with app.hostStartMenuHint, whose "GOAT › Start Host" path is wrong (Start Host is under File, window/DesktopApplicationMenu.ts:75). |
| #5631 | No crashReporter or crashDumps use in apps/desktop/src; the menu template (DesktopApplicationMenu.ts:39-215) has no logs or diagnostics item; main.ts:853-855 shows the raw stack with showErrorBox. Renderer exits are already logged (window/rendererLoadPolicy.ts:126). |
| #5639 | apps/desktop/src/main.ts:248 mkdirSync(logsDir) runs at module evaluation, before any handler; a throw there leaves Electron running with no window. |

## Decisions

- D1 (#5642, wire): additive HostFrame phone_invite_ended {subId, inviteId, reason}, reason an open enum
  replaced | expired | cancelled (crates/goat2-contracts phone.rs + subscribe/host_frame_status.rs, closed
  deserializer in closed_frames.rs). inviteId is the hashed invite id the local UI already gets in
  phone_pairing; the QR text never enters the frame. Local UI socket only, like the other phone frames.
  Older clients ignore an unknown frame type; older hosts never send it, so a new client behaves as today.
- D2 (#5642, host): PairingEvent::InviteEnded {invite_id, reason}. create_invite sends Replaced for the
  previous live invite (also the no-path branch); expire_invite_inner takes the reason (timer Expired,
  cancel_invite Cancelled, outcome-unknown Replaced). phones_feed forwards it; on a lagged receiver it
  compares the live invite it last saw with phones.live_invite_id() and sends one InviteEnded for a lost end.
- D3 (#5642, client): PhonesFeedController keeps endedInvites (last 8, newest last). DevicesSection drops
  a shown QR whose id is in endedInvites, whatever the order of the create answer and the event, and for
  replaced or cancelled shows a note that a newer code replaced it.
- D4 (#5622): a Copy pairing link button next to Cancel copies exactly invite.qr with the Clipboard API;
  the link is never rendered as text; a role=status line says copied or failed and clears with the invite.
- D5 (#5632): useCuaCopy reads the active locale and passes it: getCuaCopy(locale ?? activeLocale), so the
  compiler's memo key changes with the language and the catalog load. Every CUA card benefits.
- D6 (#5620): new catalog keys for back/forward, attach, the four send labels and two click hints;
  followUpSendButtonLabels takes a translate function. Main bot purpose: a display helper treats the exact
  host default "Your main bot" on the main bot as a sentinel and shows a localized default; stored data is
  never rewritten and user-edited purposes show as typed. A test pins the Rust literal. Palette fallbacks
  "Main bot"/"Bot" use botSidebar.roleMain/roleMember.
- D7 (#5619): WelcomePopup keeps the error text; a known class (disk_full, and any non-unknown class from
  classifyOnboardingError) renders OnboardingDiagnosticsBanner with retry, an unknown one keeps the current
  copy. The shared classifier also learns the Windows and quota spellings (os error 112/39, "not enough
  space on the disk", "disk quota exceeded"). Host: a pure FlushBackoff in attention.rs doubles the retry
  delay from 0.5 s to 30 s after consecutive failures, warns on the first failure and when the error text
  changes, and logs once when writes recover.
- D8 (#5624): hostEndpointOf adds reasonKind "port_busy" and port when the reason is the host's own
  AddrInUse line (or EADDRINUSE / os error 48, 98, 10048); main.ts host-info, the preload (validated) and
  the web normalizer carry both. Disconnected shows a localized title and guidance (close the other GOAT or
  app on port N, then File › Start Host; or start with GOAT2_HOST_PORT set to a free port) with the raw line
  under Technical details. A test pins the host message in net.rs. app.hostStartMenuHint gets the right
  menu path in nine languages. No attach to a foreign server (unchanged).
- D9 (#5639): app/dataDirBootstrap.ts prepareDesktopDataDir creates the data and logs folders and writes and
  removes a probe file. On EACCES, EPERM, EROFS or any other error main.ts writes one stderr line, schedules a
  readable dialog for whenReady (folder path, the error, how to fix, Copy Details) and exits 78, and skips
  boot. The dialog is scheduled before any other top-level work, so a later throw cannot strand the process.
  Data never moves to another folder.
- D10 (#5631): app.setPath("crashDumps", <data>/crashes) and crashReporter.start({uploadToServer:false})
  before ready when the data folder is writable. A Help menu (all platforms): Show Logs, Show Crash Reports,
  Copy Diagnostics. Diagnostics (app/desktopDiagnostics.ts) hold version, build, channel, OS, Electron,
  host phase and last error, endpoint status, crash report count and the last 40 desktop.log lines, all
  passed through @goat2/secret-redaction redactDiagnosticText, home folder shown as ~, host token never
  read. The subsystem-failure dialog reuses the readable fatal dialog with Copy Details.

## File change map

- Rust: crates/goat2-contracts/src/{phone.rs, subscribe/host_frame_status.rs, subscribe/closed_frames.rs,
  lib.rs}, tests/fixtures/host_frame/phone_invite_ended.json, tests/fixtures/invalid/host_frame/
  phone_invite_ended_extra.json; crates/goat2-host-mesh/src/{phones.rs, phones_tests.rs};
  crates/goat2-host-ws/src/ws/{feeds_status.rs, phones_feed_tests.rs}; crates/goat2-host-core/src/bot/
  attention.rs.
- Generated: packages/contracts-rs/src/generated/*, schema/HostFrame.schema.json, test/fixtures.gen.ts
  (GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated).
- packages/goat2-client: wire.ts (known frame), phonesFeed.ts (+test), onboarding/errors.ts (+test).
- apps/web: cua/cuaCopy.ts; settings/DevicesSection.tsx; onboarding/WelcomePopup.tsx;
  app/workspaceParts.tsx; host/desktopHostEndpoint.ts; host/followUpMode.ts; app/BotChat.tsx;
  threads/thread-mode/ThreadColumn.tsx; components/sidebar/HistoryNavigationButtons.tsx;
  components/chat/ComposerAttachAction.tsx; components/goatBot/goatBotPaletteItems.tsx; bot purpose display
  sites (bot-home/BotEmptyState.tsx, settings/bot/BotPicker.tsx, settings/BotsChannelsSettingsPage.tsx,
  slot-features/bot-inspector/BotInspector.tsx, settings/memory/MemoryConfigureTab.tsx) and a new
  bot-home/botPurpose.ts; host/fake-host (phone_invite_ended on replace and cancel); i18n catalogs (9 x
  app, composer, nav, settings.devices, botHome, desktop); vitest.config.ts (compiled test list); tests.
- apps/desktop: main.ts, app/hostEndpoint.ts, preload.cts, window/DesktopApplicationMenu.ts,
  i18n/desktopText.ts, new app/dataDirBootstrap.ts, app/desktopDiagnostics.ts, app/localCrashDumps.ts,
  app/fatalStartupDialog.ts and their tests.

Field chain for phone_invite_ended (PLAN-FIELD-CHAIN-01): creation phones.rs create_invite /
expire_invite_inner / invite_outcome_unknown -> PairingEvent::InviteEnded -> feeds_status.rs phones_feed
serializes HostFrame::PhoneInviteEnded -> deserialization closed_phone_invite_ended (Rust) and
@goat2/client wire.ts known types -> consumers PhonesFeedController.onFrame, DevicesSection, fake host.
reasonKind chain: creation desktop hostEndpointOf -> IPC host-info and host-endpoint-changed
(sameHostEndpoint compares it) -> preload endpointOf -> web normalize -> Disconnected.

## Activation scenarios (C-ACTIVATION-GROUNDING-01)

- #5642: test creates invite A, shows it, a second create_invite (the CLI path) replaces it; the feed test
  sees phone_invite_ended(A, replaced) and the DevicesSection test sees the QR gone and the note shown,
  including when the event arrives before the create answer.
- #5622: DevicesSection test clicks Copy pairing link; the clipboard stub receives exactly invite.qr; the
  panel text never contains it; Cancel removes the button.
- #5619: FakeHost failNextClientWrite with an ENOSPC message; the welcome greeting shows disk_full copy and
  retry, and the same button then proceeds. Rust: FlushBackoff unit test for delays and log decisions.
- #5624: hostEndpointOf with lastError "goat2-host: port 3874 is already used by another server on this
  machine (Address already in use (os error 48))" gives reasonKind port_busy, port 3874; Disconnected test
  renders the Korean title and keeps the raw line under details.
- #5639: prepareDesktopDataDir on a chmod 555 folder (POSIX) and with injected EROFS/EPERM errors; live run
  of the unpackaged app with a read-only GOAT2_DATA_DIR shows the dialog and exits 78 (before: stays alive).
- #5631: menu template test for the Help items on darwin, win32, linux; diagnostics test proves tokens and
  keys from the log tail are redacted and the host token never appears; startLocalCrashDumps test with
  fakes; live run produces a minidump under <data>/crashes after a forced crash.
- #5620 and #5632: component tests in Korean (compiled project for the CUA card).

## Verification plan (run on baseline a08afd3be7, exit codes)

- pnpm check:i18n: exit 0, reads apps/web/src/i18n/translations/* (10311 keys, 0 missing).
- node scripts/check-discipline.ts origin/goat2: exit 0, reads the diff against origin/goat2.
- pnpm check:frontend --changed origin/goat2: exit 0, reads changed web files.
- pnpm -r typecheck, pnpm check:ratchets: run at C on the final head.
- Tests: vitest for touched web files (unit and unit-compiled), node --test for touched desktop files and
  packages/goat2-client, cargo test -p goat2-contracts -p goat2-host-mesh -p goat2-host-ws, cargo test -p
  goat2-host-core attention, cargo fmt --check, cargo clippy on touched crates.
- CI labels: none. Coordinator policy update (2026-12-13): every check runs locally with receipts in the PR body,
  and the Ready PR runs Fast CI only. No ci:mobile, no ci:full.

## Active branches and SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| goat/9d6a3803 | this lane | wp1 | base a08afd3be7; goat2 12a55f7e54 merged in at a6c1c2794c (no rebase); head in the PR |

## Verification proofs

Filled at C: see "C: local gates" below.

## Open gaps

- An invite end that happens while the desktop is disconnected is not replayed; the client hides a QR made before the
  connection dropped (connection generation) with a neutral note, and the host expires an unscanned invite in 2 minutes.
- The read-only data folder dialog is English: no renderer catalog exists before the first window.
- GOAT 2 Mobile still shows the stored main bot purpose as written (apps/mobile out of scope).

## Plan amendments after architect consultation (round 1)

Architect: task thr_856aad6f4b35226986617e85391ceb5e (codex gpt-6.1-terra xhigh, read-only), verdict MISALIGNED on
plan revision 1. Main dispositions:

- D1/D2 amended (accepted). Reasons: replaced | expired | cancelled | used | ended (open enum; an unknown reason still
  ends the QR on the client). Every removal of the live invite records one end under the pairing lock and sends the
  event after releasing it: create_invite replacing it (replaced), the no-path branch (replaced: the node took the
  newer invite), cancel_invite (cancelled), the expiry timer (expired), burn-on-accept at phones.rs:1662-1668 (used),
  invite_outcome_unknown (ended: the host does not know a replacement happened). The host keeps a bounded history of
  invite ends with a sequence number, pruned to the invite lifetime (2 minutes, phones.rs:323). phones_feed replays
  that history on subscribe (so a reconnect learns about an invite that ended while the client was away) and, on a
  lagged receiver, re-sends every end newer than the last one it forwarded. This replaces the last-seen-id idea and
  closes the reconnect gap listed in Open gaps.
- D3 amended (accepted): client tombstones keyed by inviteId (last 16); replaced shows "a newer code replaced this
  one", cancelled, used, ended and unknown reasons show a neutral "this code is no longer valid", expired dismisses
  silently as the local timer does today.
- D4 amended (accepted): the copy status is scoped to the invite id it was made for; a missing Clipboard API counts as
  failed; the link never reaches logs or diagnostics.
- D5 amended (accepted): an explicit locale whose catalog loads later stays stale with locale ?? active. i18n exports
  useWebCatalogRevision() (a counter bumped by every catalog load and language change, the events that already notify
  subscribers); useCuaCopy keys getCuaCopy on (locale, revision). Compiled tests cover a cold implicit locale and a cold
  explicit locale.
- D6 wording (accepted): a user who typed exactly "Your main bot" also sees the localized default; edit forms and saved
  data keep the stored text. Palette descriptions use the helper.
- D7 amended (accepted): the worker waits the backoff delay after every wake, so repeated dirty notifications cannot
  shorten it; a panicked flush task counts as a failure and keeps the state dirty; success resets the backoff.
- D8 amended (accepted): only the host's own line "port N is already used by another server on this machine" maps to
  port_busy (raw EADDRINUSE alone does not); both equality checks (app/hostEndpoint.ts sameHostEndpoint and
  preload.cts:104) and all three endpoint types carry the fields.
- D9 amended (entry-module isolation rejected, failure flow accepted). Observed: a packaged-layout Electron 45 probe
  (Electron.app with Resources/app holding an ESM main that throws at top level) never fired whenReady and never ran a
  timer registered before the throw; the process stayed alive with no window, exactly #5639. So the fix must not
  throw. The check runs right after DATA_DIR resolves, before app.setPath and the compile cache; on failure main.ts
  registers the whenReady dialog first, skips the compile cache, crash reporter, log folder and boot, and finishes
  module evaluation without touching the folder. Rejected: moving main.ts behind a new entry chunk, because the compile
  cache must start before the first lazy chunk (main.ts:207, P14-7) and main.ts is the measured boot chunk
  (scripts/bundle-main.ts). Proof: the same packaged-layout harness with the real desktop bundle, before (stays alive)
  and after (dialog, exit 78).
- D10 amended (accepted): crashDumps is set after userData and before crashReporter.start, both before ready and before
  any window; one Help menu after Window on every platform; the log tail is bounded to the last 64 KiB and 40 lines;
  missing logs or crash folders are handled; dumps stay local.

Reflection on the amended plan: requested from the same architect before A closes.

## Plan amendments after architect reflection (round 2)

Reflection on revision 2: MISALIGNED with three gaps; D9's same-chunk approach accepted. Dispositions:

- detach() (phones.rs:803-818) also clears the live invite: it records an ended invite end like the other removal
  sites, with a test for registration loss (accepted).
- History and tombstones (amended): the host history holds at most 64 ends and drops entries older than the 2-minute
  invite lifetime. A lagged phones_feed re-sends every end still in the history (the client ignores ids it already
  has), so no cursor can skip a lower sequence. No replay on subscribe. A reconnect or host restart is handled on the
  client instead: PhonesFeed carries a connection generation bumped in onOpen, and DevicesSection hides a QR created
  under an older generation with a neutral "connection dropped, show a new code" note. It does not cancel that invite:
  a phone that scanned during the blip still shows up through the host's replay of waiting pairings, and an unscanned
  invite expires on the host within 2 minutes. Client tombstones keep 64 ends; evicting one before its create answer
  would need 64 invite ends inside the few milliseconds between create_invite returning and its answer being sent,
  while every create is serialized by the phones change lock (phones.rs:1157).
- D9 (amended): main.ts keeps one boot chunk. B lists every module-level statement after DATA_DIR resolves and guards
  each one that touches the data folder or can throw on the failure path (compile cache, log folder and files, crash
  reporter, boot dispatch, warm mode, swap guard). The failure path: one stderr line, a whenReady handler that shows the
  dialog inside try/catch and exits 78 in finally, and a 30-second fallback timer that exits 78 if ready never fires.
  Unit tests cover the probe and the dialog flow with fakes (dialog throws, Copy Details); the packaged-layout live
  run covers the wiring.

## A-gate round 1 (independent reviewer) and dispositions

Reviewer: task thr_8ef9eb201fe6d1b2e6132c8e761b4ce9 (codex xai/grok-4.7 xhigh, read-only) on plan revision 2.
Verdict: GO-WITH-FIXES (blockers=2). All eight root causes confirmed at a08afd3be7; phone_invite_ended needs no
apps/mobile change (phonesFeed.ts:162 default branch, handshake.ts:116 drops unknown types on the phone socket,
transport.ts:284 forwards unknown objects to listeners that ignore them; no Swift or Kotlin HostFrame switch).

- P1-1 D9 exit ordering (folded): the failure branch registers app.whenReady() before anything else and exits 78 only
  inside that callback after the dialog (finally), never at module scope; setPath, the compile cache, the log folder,
  RotatingLogFile, the crash reporter and boot are all skipped. The probe's error picks the copy: ENOSPC or EDQUOT says
  the disk is full (free space, then reopen GOAT); EACCES, EPERM and EROFS say the folder is not writable (fix
  permissions or choose another GOAT2_DATA_DIR); anything else shows the error with the folder.
- P1-2 welcome retry (folded): OnboardingDiagnosticsBanner shows Retry only for retryable classes and disk_full is not
  retryable (errors.ts:217). WelcomePopup renders the banner without onRetry; the greeting and ready primary buttons
  stay enabled and remain the retry. isRetryable("disk_full") is unchanged. The test asserts the disk_full title, then
  presses the same primary button after the write succeeds.
- P2-3 lag (folded via round 2): a lagged feed re-sends every end in the bounded host history.
- P2-4 event order (folded): InviteEnded is sent after the Ended events of the pairings on that invite, so
  phones_tests.rs:856 and :1036 keep reading Ended first.
- P2-5 backoff (folded): the error arm marks the state dirty again at once; the backoff delay applies at the top of the
  next loop, so a shutdown flush (runtime/no_bots.rs:66) still sees dirty state.
- P2-6 purpose (folded): editCards.tsx:58 and NewBot.tsx:152 keep the stored string; palette descriptions show the
  localized default and keep the raw purpose in searchTerms.
- P2-7 reasonKind hops (folded): copied at main.ts host-info (:700), sent whole on the changed event, rebuilt and
  compared in preload.cts (:89, :104), kept by desktopHostEndpoint.ts normalize (:31).
- P2-8 diagnostics (folded): Copy Diagnostics never serializes HostEndpoint or a pairing link; it holds the endpoint
  status, the redacted down reason and the redacted desktop.log tail.
- P3-9 verifiers (noted): pnpm check:ratchets runs scripts/lib/desktop-i18n.test.ts (DESKTOP_TEXT_EN equals
  desktop.<id> in the English catalog); bot-home is outside the hard-coded scanner, so the Korean purpose test covers it.
- GOAT 1 (916b5ccc1b2) shows the pairing URL in the panel and in a dialog when the clipboard is missing
  (AuthorizedClientsSettings.tsx:330, :444). This plan keeps the link out of the panel, as #5622 asks.

A verdict: near-pass. Both P1 blockers folded as concrete amendments; P2/P3 folded; no rebuttals.

## B: as built

Regression tests per issue (each fails on a08afd3be7 for the reported reason and passes on the head):

- #5632: apps/web/src/settings/ComputerUseCursorSettingsCard.locale.test.tsx, in the React Compiler project too (a cold
  implicit and a cold explicit ko catalog).
- #5620: apps/web/src/bot-home/koreanShell.test.tsx (back, forward, attach, the four send labels, the main bot purpose,
  palette descriptions, and the sentinel pinned to crates/goat2-host-core/src/bot/registry.rs).
- #5622: apps/web/src/settings/pairPhoneInviteLink.test.tsx (copies exactly invite.qr, never renders it, clipboard
  refusal in Korean).
- #5642: crates/goat2-host-mesh/src/phones_tests.rs (each end once with its reason, the expiry timer, bounded history);
  crates/goat2-host-ws/src/ws/phones_feed_tests.rs (the exact frame; the lag re-send, which fails without the re-send
  loop; used after an accepted pairing's end); packages/goat2-client/src/phonesFeed.test.ts; pairPhoneInviteLink.test.tsx
  (QR dropped on replace, after a dropped connection, and when its create answer arrives after a reconnect);
  goat2-contracts fixtures (valid frame, extra field refused).
- #5619: apps/web/src/onboarding/WelcomePopup.test.tsx, packages/goat2-client/src/onboarding/onboarding.test.ts,
  crates/goat2-host-kit/src/backoff.rs write_retry_tests.
- #5624: apps/desktop/src/app/hostEndpoint.test.ts (pins the net.rs line), apps/desktop/src/preload.hostEndpoint.test.ts,
  apps/web/src/app/hostPortBusy.test.tsx.
- #5631: apps/desktop/src/app/{localCrashDumps,desktopDiagnostics,startupDiagnostics}.test.ts,
  window/DesktopApplicationMenu.test.ts, bootBundle.test.ts (no boot chunk imports @goat2/secret-redaction).
- #5639: apps/desktop/src/app/{dataDirBootstrap,fatalStartupDialog,startupDiagnostics}.test.ts (ready, dialog, exit 78,
  the 30 s fallback, a failing dialog, Copy Details waiting for Electron 45's async clipboard).

Changes made during C: main.ts's startup and Help wiring moved to app/startupDiagnostics.ts (main.ts and preload.cts stay
at the 1000-line cap; the module imports only Electron's types so node tests cover it). WriteRetryBackoff moved to
goat2-host-kit. displayBotPurpose moved into bot-home/copy.ts, which slot features may import. Electron 45's
clipboard.writeText answers a promise: the fatal dialog exits once Copy Details settled (at most 2 s), and Help says Copied
only after the write. After merging goat2 12a55f7e54: the host-core line ratchet, a clippy nonminimal_bool and an unused
import were fixed.

## Live packaged-layout proofs (macOS, Electron 45.5.0, scratch data dirs and HOME, scrubbed env, free port)

- #5639 before (a08afd3be7 bundle): read-only GOAT2_DATA_DIR, the process is alive after 10 s with no window, empty
  stdout and stderr, the folder untouched.
- #5639 after (final desktop bundle): one stderr line "GOAT 2 cannot use its data folder <dir>/logs (EACCES): ...", one
  alert window, the folder stays empty. Pressing Quit could not be automated (macOS asked for automation permission), so
  exit 78 itself rests on startupDiagnostics.test.ts and fatalStartupDialog.test.ts.
- #5631 before: SIGSEGV of the main process leaves no crash folder or dump. After: crashes/ (attachments, completed, new,
  pending, settings.dat) exists within a second of launch, and SIGSEGV writes a minidump (918,944 bytes) to
  crashes/pending.
- Boot chunk after the lazy Copy Diagnostics: main.js 159.3 KiB, 61 modules, 14 lazy chunks, no import of
  @goat2/secret-redaction.

## C-gate round 1 (on 511ab04888) and dispositions

- anthropic/claude-opus-5-5 xhigh (task thr_652dc1ab4b1f30d5cda9f54d83820e7a): PASS, 0 P0/P1. P2 secret-redaction in the
  boot chunk: fixed (lazy import in Copy Diagnostics, boot-chunk test). P2 no host-ws feed test: fixed (exact frame and
  lag re-send tests). P3 home masking by substring: fixed (whole folder names, escaped and forward-slash spellings). P3
  no-path create announced replaced: now ended. P3 doc backticks: fixed. P3 end-before-create web case: covered by
  DevicesSection reading endedInvites on every render (no separate test).
- xai/grok-4.7 xhigh (task thr_84a26a154c4b69b5ac1c0487d2e4583e): PASS, 0 P0/P1. P2 a create answer that arrives after a
  reconnect kept a possibly dead QR: fixed (the QR carries the connection the create went out on; the new test fails
  without the fix in both projects).
- The full host-ws run then caught that the older feed test raced the accepted invite's new used end against the list
  frame; it now reads all three frames and checks the invite end follows the pairing end.
- GOAT 1 (916b5ccc1b2) differences both reviewers named: v1 renders the pairing URL in the panel and in a dialog when the
  clipboard fails (this slice never renders it, as #5622 asks); v1 scans for a free backend port when none is set (GOAT 2
  keeps its fixed per-channel port and explains the conflict); v1 had Open logs in Settings › Diagnostics and its recovery
  dialog (GOAT 2 adds the Help menu); v1 had no crash reporter and no invite-ended signal.

No P0/P1 from either reviewer, so no round 2 (AGENTS.md review rules: round 2 only after a P0/P1).
## C: local gates (macOS, this lane's worktree, scrubbed child envs)

Code head 0bdface4f9 (goat2 12a55f7e54 merged in). The full run below was on bc2e127439. 0bdface4f9 then changed
DevicesSection.tsx, its test and phones_feed_tests.rs; the suites that cover them ran again and are marked "(0bdface4f9)".

| Command | Result |
|---|---|
| pnpm -r typecheck | exit 0; @goat2/web again exit 0 (0bdface4f9) |
| pnpm check:ratchets | exit 0 (host-core-src-lines 119807 / 119810) |
| pnpm check:i18n | exit 0: 9 languages, 10398 keys, 0 missing, 0 hard-coded |
| pnpm check:frontend --changed origin/goat2 | exit 0 (also 0bdface4f9) |
| pnpm check:parity | exit 0, 0 findings |
| node scripts/check-discipline.ts origin/goat2 | 0 findings (also 0bdface4f9) |
| pnpm --filter @goat2/client test | 225 files, 2187 passed |
| pnpm --filter @goat2/desktop test | 1825 tests: 1820 passed, 0 failed, 5 skipped (existing platform skips: archive extraction, AppImage) |
| apps/web pnpm test (unit + unit-compiled) (0bdface4f9) | 1193 files: 8096 passed, 1 skipped |
| apps/web pnpm test:browser (0bdface4f9) | 976 tests: 975 passed, 1 failed (MarkdownFileLinkActions.browser.test.tsx "Frame was detached"; not in this diff; 3/3 passed alone) |
| cargo fmt --all --check | exit 0 (0bdface4f9) |
| cargo clippy --workspace --all-targets --locked -- -D warnings | exit 0; -p goat2-host-ws again exit 0 (0bdface4f9) |
| cargo test -p goat2-contracts --locked | exit 0 (generated TS, schema and fixture drift included) |
| cargo test -p goat2-host-kit --locked | 266 passed |
| cargo test -p goat2-host-mesh --locked --lib -- --skip pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once | 289 passed, 0 failed, 1 ignored (the skipped test hangs on a08afd3be7 too) |
| cargo test -p goat2-host-ws --locked --no-fail-fast (0bdface4f9) | lib 413 passed, 1 ignored; peer_compression 5; route_wire_classification 4; wire_budget 5 |
| cargo test -p goat2-host-core --locked | 808 passed, 5 failed: the four worktree::host_tests::removal_tests that fail the same way on a08afd3be7 (t-core-removal-base), and scheduled_tasks::cadence_tests::ticker_loop_backs_off_on_claim_error_and_empty_due_claim_and_wakes_on_notify_or_shutdown (a wall-clock bound: shutdown woke in 1.08 s under full-suite load; 5/5 passed alone, passed in the earlier full run; scheduled_tasks is not in this diff) |

Load notes: one host-ws run hit wire_budget's turn-streaming-chunks virtual-time limit while the full web suite ran
(load average about 24); 3/3 passed alone and in the full --no-fail-fast run above.

RED proofs run in C: the lag re-send test fails (no frame within 10 s) with the re-send loop removed; the reconnect
create test fails in both web projects with the connection read at answer time; the async clipboard test fails with the
old exit in finally.

NOT RUN: pressing Quit in the live read-only dialog (macOS automation permission prompt; exit 78 is unit-tested);
pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once (hangs on the base too); the desktop changes on
Windows and Linux (menu templates for darwin, win32 and linux are unit-tested); apps/mobile (untouched); CI opt-in jobs
(coordinator policy: Fast CI only).
