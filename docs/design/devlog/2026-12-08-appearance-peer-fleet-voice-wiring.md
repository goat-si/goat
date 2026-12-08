# Appearance sync, peer connect, Fleet complete-drain and voice preferences wiring

## Goal

Four host and web paths that were built but never connected work end to end on a real host:

1. Settings > Appearance reads and saves through the host, and live theme or machine colour changes made by an agent or another window show in every open window.
2. The Connect button on a remote machine in Settings > Machines never stays disabled on "Connecting…".
3. A draining machine in Fleet can be finished (complete-drain) from the UI, and drain states refresh while a machine drains.
4. The voice dictation preferences in Settings > Voice (language, transcribe after stop, push to talk) change how the composer dictates.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `f611966c95` (2026-12-08); the branch was later rebased onto `c31eb00a89`. Each defect was inferred from reading code on the baseline and then proven by a regression test that failed on it:

- APPEARANCE-SYNC (P0): the host pushed `appearance_updated` (`crates/goat2-host-ws/src/ws/mod.rs:1085-1100`), but `ClientFrame` had no `read_appearance` or `update_appearance` variant and `host_status` had no `appearanceSync`. Only the in-page fake host answered them (`apps/web/src/host/fakeHost.ts:1612-1645`). `watchAppearance` (`apps/web/src/host/client.ts:4218`) had no production caller, so `apps/web/src/v1/seam/goat2/appearanceHostSync.ts` stayed "unsupported" on a real host.
- PEER-CONNECT-STUCK (P1): `open_machine` discarded the result of `fetch_host_status_for_member` in both connected paths (`crates/goat2-host-mesh/src/pen_links/machines.rs:441-446,459-464`) and answered Ok, while `PeerConnectButton` re-enabled only on a refusal (`apps/web/src/settings/MachinesSettingsPage.tsx:166-178`).
- FLEET-COMPLETE-DRAIN (P1): `mutateFleetDrainState` accepted `complete-drain` (`apps/web/src/fleet/fleetControlClient.ts:23,143-195`), but `useFleetControlSync` exposed only cordon and drain and no menu item called it; drain states refreshed only on membership change.
- VOICE-PREFS-WIRE (P1): `goat2:voice-preferences:v1` was written by `apps/web/src/settings/VoiceSettingsPage.tsx:63-108` and read nowhere; `apps/web/src/v1/seam/goat2/composer/ComposerVoiceControl.tsx:116,186` hard-coded `navigator.language`.

## Decisions

- The appearance frames copy the keybindings frames: closed frames, answered inline, local UI connections only (phones get `not_authorized`), gated on `host_status.appearanceSync` (local connections only). The wire shape follows the web client: patch fields flat on the frame, `themeId` null or blank clears the palette, the answer in `value.appearance`.
- `update_appearance` changes only `themeMode`, `themeId` and `customThemes`; the environment theme and machine colour stay with `appearance.theme_set` and `machine.color_set`. Imported themes are checked for safety (bounded count, unique ids, colour syntax, sanitized CSS, RFC 3339 `updatedAt`), not contrast: the client already checks an import's canvas/text contrast. Colour roles no client can apply (names outside ASCII letters, digits, `-`, `_`, such as `editor.background`) are dropped instead of refusing the save, because the importer keeps every key of an imported file.
- Web ordering rule for live pushes (`appearanceHostSync.ts`): a push during this window's pending save is held and applied only if it matches the save's answer, otherwise the window re-reads; a push during a read is kept and, when it differs from the read's answer, the window reads once more (the host answers reads inline while a separate task sends pushes, so either may arrive first). Pushed values are never written back.
- `open_machine` returns the new `MachineOpError::StatusUnavailable` when the post-connect status read fails and no status is cached; `OpenMachine` maps it to a passing, retryable `not_available`. The UI re-enables Connect on a refusal and offers "Try again" 15 seconds after an accepted Connect that brought no sample.
- Fleet: "Finish drain" sits right after the drain item while a machine drains; a refusal (runs still active) reverts the row and shows the host's message; drain states are re-read every 5 seconds only while a machine drains.
- Voice: `transcribeAfterStop` keeps the GOAT 2 meaning that matches the Settings copy ("Transcribe automatically after stopping", default on): off holds the recording on the device until the person presses Transcribe, and no live stream opens. GOAT 1's flag of the same name (default off) meant "skip the live preview and transcribe after stop"; adopting it would need a new default and copy. Push to talk is Alt+Space inside the composer, as Settings shows.
- Implementation subagents ran Opus 5.5 (high) and review ran Terra (xhigh), per the owner's directive for this wave.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_wave_i_appearance_fleet_voice` | Wave-I | all four defects | code head `17ee6a7ca5`, Terra APPROVE (2026-12-08) |

## Verification Proofs

Red-first, observed by the coordinator on the branch (each new test failed with the fix reverted and passed with it):

- Voice: 8 composer tests failed on the original `ComposerVoiceControl.tsx`; 32 voice/settings/composer tests pass.
- Appearance web: 6 of 9 live-push tests failed on the original `appearanceHostSync.ts`; the push-overtakes-read test failed on `5976b9b922`; 11 live tests pass.
- Fleet: 5 of 14 failed with the seven Fleet source files reverted; 206 Fleet, Fleet screen and i18n tests pass.
- Peer connect: 2 of 3 new `goat2-host-mesh` tests failed with `machines.rs` reverted; `cargo test -p goat2-host-mesh --lib` 178 passed, 1 ignored; the page test failed on the original page; 18 page tests pass.
- Appearance host (reported by the implementing subagent, rerun below): `appearance_frames` 3 of 4 failed on the baseline, `appearance_ws` failed at `appearanceSync`, the phone test got `bad_frame` instead of `not_authorized`.
- Review: Terra xhigh round 1 on `5976b9b922` requested changes (one P1, two P2); all three were fixed with regression tests.


Coordinator runs on the reviewed code head `17ee6a7ca5` (rebased on `c31eb00a89`), 2026-12-08:

- `cargo test -p goat2-contracts --test generated`: pass (regenerated contracts match after the rebase).
- `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0. `node scripts/check-web-i18n.ts`: exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `cargo fmt --check` failed once on the new color-role test; fixed by rustfmt in `17ee6a7ca5`.
- Review: Terra xhigh round 1 on `5976b9b922` REQUEST_CHANGES (P1 push overtaking a read, P2 editor colour roles, P2 held push to talk); round 2 on `8f7cc11fa1` REQUEST_CHANGES (P1 stale pristine first read uploading cached themes); narrow confirmation on `17ee6a7ca5`: APPROVE. Each fix has a regression test that failed on the reviewed head before it.

NOT RUN at push time (still running on a loaded 4-core box, reported separately): `cargo test -p goat2-contracts` (full), `cargo test -p goat2-host-ws`, `cargo test -p goat2-host-core --lib` (full), `cargo test -p goat2-host --test appearance_ws --test phone_ws --test keybindings_ws --test client_settings_ws --test admission`, `cargo clippy ... -D warnings` on the touched crates, and the final web unit run.

## Open Gaps

- NOT RUN: browser-project and Playwright suites, the packaged app against a live host, the two-host mesh integration tests, a 50-run load proof of the new mesh tests (no fake child or deadline is involved).
- Alt+Space may be taken by the Windows window menu before the page sees it.
