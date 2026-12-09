# 2026-12-09 Remote live access S3 (Web/Desktop Settings) and #4146 follow-ups

Branch `goat/f489b0e8` (GOAT-managed worktree), base `origin/goat2` @ `d04009cf6b` (contains #4818 `dfe170a3a8`).
Class C3 (web UI over an existing contract + host copy + a two-host test; no contract or wire change).
Out of scope (other lanes): `apps/mobile/` (S4), `crates/goat2-host-cua/src/cua/action_outcome.rs`,
`crates/goat2-host-core/src/{worktree,appearance,projects,channels,bot}/`,
`apps/web/src/v1/seam/goat2/GeneralSettingsScreen.tsx`, `apps/web/src/host/client/`.

## Audit (origin/goat2 d04009cf6b, read from code)

- S1/S2 shipped `HostSettings.remoteLiveAccess` (`crates/goat2-contracts/src/live_access.rs`), the person-only
  `update_settings.remoteLiveAccess` patch (`client_frame_settings_projects.rs:780`), the owner fence and
  `live_access/1`. No web UI reads or writes it; `packages/goat2-client/src/settings.ts:88` only has the default.
- The sending host refuses `remoteLiveAccess` to a peer without `live_access/1` with `remote_outdated` and the
  sentence "<label> runs an older GOAT 2; update it to choose what other devices may watch and control there"
  (`crates/goat2-host-core/src/mcp/remote_dispatch/ui_panel.rs:688`, `:765`). No host_status or fleet field tells
  the client up front whether a peer has `live_access/1`.
- The remote settings stream forwards the peer's own settings JSON unchanged (only `machine` is inserted,
  `crates/goat2-host-ws/src/ws/remote_settings.rs:1040`), so a pre-#4818 peer's settings carry no
  `remoteLiveAccess` key. Every #4818 host serializes the key (`serde(default)`, never skipped) and always enforces
  (`Host::live_access()` is Some). The key's presence on a settings frame is therefore the up-front signal that the
  machine enforces live access, and `remote_outdated` on write is the backstop.
- An older *home* host decodes `update_settings` without `deny_unknown_fields` and would drop the field and answer
  ok. Its own settings frame also lacks the key, so the UI checks the home host's settings too.
- #4146 copy: `computer_use_disabled` next steps tell the reader to turn computer use on, and two name
  `Settings > Permissions`: `crates/goat2-host-cua/src/cua/engine/app_engine.rs:15`, `:447-450`,
  `crates/goat2-host-cua/src/cua/engine/stop.rs:394-395`, `crates/goat2-host-core/src/core/commands/computer_use.rs:351-353`.
  Agents can no longer turn it on (`agent_value_refusal`, `goat2-host-ports/src/control/settings.rs:899`).
- #4146 test gap: `crates/goat2-host/tests/remote_settings_mcp.rs` has no case for an agent raising
  `computerUseEnabled: true` on `host`. `environment.settings_update` builds and validates the frame
  (`build_update_frame` -> `validate_patch` -> `agent_value_refusal`) before `fence_and_authorize_write`
  (`crates/goat2-host-core/src/control/settings.rs:95-110`), so the refusal should come before any approval card.
- GOAT 1: no remote live access setting (only per-device `allowControl`, `apps/web/src/v1/seam/state/device.ts:562`).
  Nothing to lift.

## Plan

### UI (apps/web)
- New pure module `apps/web/src/settings/remoteLiveAccess.ts`: surfaces and modes in order; `resolveRemoteLiveAccess`
  (absent fields read as `control`, as the host does); `liveAccessSupport({ target, home, isRemote })` ->
  `loading | ready | target_outdated | home_outdated` from the `remoteLiveAccess` key on the target's and the home
  host's settings; `useHomeKnowsLiveAccess(client)` (shared `createClientWatch` over `client.watchSettings`, no new effect).
- New `apps/web/src/settings/RemoteLiveAccessCard.tsx`: one card on Settings > Computer use, under the cursor card and
  outside the remote-computer-use notice (it only needs `update_settings`): rows Devices, Desktop, Browser, each a
  3-option radio group Off / View / Control (same segmented control and keyboard model as the cursor name-label
  control), a legend line explaining the three levels and that lowering ends live views and takeovers at once, and
  "only a person can change this". Optimistic per-surface patch `{ remoteLiveAccess: { <surface>: mode } }` through
  the page's scoped `savePatch` (local, one remote machine, or All environments fan-out with the existing toast).
- Honest older-machine copy: `target_outdated` -> controls disabled and "<machine> runs an older GOAT 2 that cannot
  limit remote live access; update it to choose what other devices may watch and control there". `home_outdated` ->
  disabled and "Update the GOAT 2 host this app is connected to before changing remote live access on <machine>".
  A write answered `remote_outdated` flips the card to `target_outdated` for that scope generation.
- `scopedHostSettings.ts`: the failed save outcome also carries the host's `reason` (single-target paths) so the card
  can tell `remote_outdated` from other failures. No change to existing callers.
- Settings search: one entry `computer-use-remote-live-access` (keywords remote, live view, take over, control, phone,
  watch) pointing at /settings/computer-use.
- i18n: new keys in `settings.computerUse.json` for all 9 locales (en, de, es, fr, ja, ko, pt-BR, ru, zh); `pnpm check:i18n`.
- Fake host (`apps/web/src/host/fake-host`) applies `remoteLiveAccess` patches so the demo and screenshots show it.

### Host copy (#4146)
- `goat2-host-cua`: one `COMPUTER_USE_DISABLED_MESSAGE` / `COMPUTER_USE_DISABLED_NEXT_STEP` pair naming
  Settings > Computer use and saying only a person can turn it on (ask them; stop desktop app work until they do; then
  make a new request). Used by `readiness`, `availability_diagnostic`, `disabled_error` and host-core's
  `screen_app_diagnostic`. The existing fixture at `engine/tests/fixtures_grants_pause_tests.rs:227` follows.

### Remote pre-approval test (#4146)
- `remote_settings_mcp.rs`: `mcp_remote_agent_cannot_turn_computer_use_on_before_any_approval`. A full-access agent
  turns Mac B off (allowed). Then an approval-required thread and a full-access thread each send
  `{host: "device-b", patch: {computerUseEnabled: true}}`: status error, reason `setting_person_only_enable`,
  no `RequestOpened` approval in the gated thread's log, and Mac B stays off.

## Tests (red first)
- `remoteLiveAccess.test.ts`: support states (local new, local old, remote new + home new, remote old, home old),
  defaults for absent fields.
- `RemoteLiveAccessCard.test.tsx` (jsdom, fake transport like `ComputerUseRemote.test.tsx`): renders three groups
  with the host's modes; choosing View on Desktop sends `update_settings` with `remoteLiveAccess: {desktop: "view"}`
  and `machine` for a remote scope; an older target (settings without the key) disables the groups, shows the
  outdated copy and sends nothing; a write answered `remote_outdated` shows the outdated copy.
- host-cua unit test: every `computer_use_disabled` answer names Settings > Computer use, never Settings > Permissions,
  and never tells the reader to turn it on itself. Red on the old strings.
- The remote pre-approval test: red with `agent_value_refusal` disabled in `validate_patch`.

## Gates
`cargo test -p goat2-host-cua`, `-p goat2-host-core` (touched modules), `-p goat2-host --test remote_settings_mcp`;
web vitest for the new and touched files, `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets`,
`python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`.
Light and Dark before/after screenshots of Settings > Computer use via `scripts/pr-evidence-upload.sh`.

## A-gate (Grok 4.7 xhigh)

Round 1 FAIL on two P1s; audit claims (a)-(d) and the GOAT 1 finding held. Both taken into the build, no second plan
round (the C-gate reviews the result):

1. All environments fanned the setting out to every online machine while an older one answers `remote_outdated` only
   for itself, so a partial save could leave a machine at `control` while the person believes access is lowered. The
   card is read only in All environments (`all_environments` support state) and asks for one machine.
2. `defaultFakeHostSettings` had no `remoteLiveAccess`, so the demo would read as an older host. Added, and the
   demo applies `update_settings.remoteLiveAccess`.

P2s: the support predicate reads the key on the raw frame (`hasOwnProperty`, pinned by a unit test);
`check_cua_available` now answers the shared person-only text. Kept as is: the composer's
"Computer use is off. Turn it on in Settings to mention apps." (`packages/goat2-client/src/composerCatalogRpc.ts:298`)
speaks to the person in the composer, who can turn it on.

## Build decisions

- Copy: `COMPUTER_USE_DISABLED_MESSAGE`, `_NEXT_STEP` and `_TEXT` in `goat2-host-cua` (`cua/engine/mod.rs`), used by
  `readiness`, `availability_diagnostic`, `disabled_error`, host-core `screen_app_diagnostic` and `check_cua_available`.
- The card lives in `apps/web/src/settings/RemoteLiveAccessCard.tsx`, keyed on the page's scope generation (no reset
  effect); the home host's knowledge of the key comes from a shared `createClientWatch` over `watchSettings` (no effect).
- `ScopedHostSettingsSaveOutcome` failures from one machine carry the host's `reason`; existing callers ignore it.
- Search: `remote-live-access` entry in `settingsSearchExtra.ts`, anchored at `#remote-live-access`.

## C-gate (Grok 4.7 xhigh)

Round 1 FAIL on one P1, fixed (repo rule: at most two rounds; no round 2 needed for a P2/P3-only remainder):

1. P1: a save still in flight when the machine scope changed wrote the old machine's snapshot into the page's
   settings (the card is keyed on the scope generation, but the old promise still called `onSaved`). The card now
   drops a late answer when the page's current generation (read through the page's ref) moved, and a success
   applies only `remoteLiveAccess` to the current snapshot. Test: `a save that answers after the machine changed
   leaves the new machine's levels alone` (red before the fix: Mac A showed Mac B's pending Off).
2. P2: the radios stayed disabled during a save, so an arrow key lost focus. They stay enabled; input is ignored
   while a save is pending (as in the cursor card).
3. P3: before a settings frame arrived every surface showed Control. No level is checked until then (first option
   takes the tab stop). Test: `checks no level until the machine's settings arrive` (red before).

## Verification

Observed on the lane machine (macOS), merged head (origin/goat2 9036d9bec1 merged in once; no rebase):

- Red first: host-cua `disabled_toggle_fails_closed_on_readiness_and_calls` and host-core
  `disabled_diagnostic_says_only_a_person_turns_computer_use_on` failed on the old strings; the remote test
  `mcp_remote_agent_cannot_turn_computer_use_on_before_any_approval` failed (`needs_human` approval card for Mac B)
  with `agent_value_refusal` disabled in `validate_patch`; the 6 card tests failed with the card unmounted from the
  page; the two C-gate tests failed before their fixes.
- `cargo test -p goat2-host-cua --lib`: 724 passed. `cargo test -p goat2-host-core --lib -- cua:: extra_dispatch:: control::`:
  148 passed. `cargo test -p goat2-host --test remote_settings_mcp`: 8 passed. Clippy `-D warnings` on goat2-host-cua,
  goat2-host-core (all targets) and the remote_settings_mcp test; `cargo fmt --check`: clean.
- Web: vitest `src/settings src/host/fake-host src/i18n` all passed; `pnpm -r typecheck`, `pnpm check:i18n` (9 languages,
  0 missing, 0 new hard-coded text), `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` (0 problems),
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- Light and Dark before/after screenshots of Settings > Computer use on the fake host (Playwright, not committed).

NOT RUN: a live two-machine check against a real older peer (the outdated paths are covered by the jsdom tests and
the host's own `remote_outdated` tests); Linux and Windows runs; full CI (`scripts/ci-full.sh`); the phone
(`apps/mobile` is the S4 lane).
