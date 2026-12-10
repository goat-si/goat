# Engine helper retirement (Node Exit EH-1)

## Goal

Run Slack, Cursor, Muse and OpenCode (1.x and 2.x) on their native Rust drivers by default, so a host never starts the
Node process `apps/engine-helper` for them, keep `=0` as a one-cycle escape hatch back to the helper for the 3OS soak,
and list every remaining reference to the helper so EH-2 can delete it in one PR once 3OS `ci:full` is green.

## Baseline

- `origin/goat2` `a0c7543f81` (2026-12-11), after the native drivers landed opt-in: Slack #5132 (`GOAT2_SLACK_NATIVE`), Cursor
  #5135 + #5150 (`GOAT2_CURSOR_NATIVE`), Muse #5153 (`GOAT2_MUSE_NATIVE`), OpenCode 1.x/2.x #5162 (`GOAT2_OPENCODE_NATIVE`).
- Branch `goat2_eh1-native-default`.
- Before this branch the four switches were opt-in with four different parsers: Cursor took `1/true/yes/on`, Slack
  `1/true`, Muse and OpenCode exactly `1`.
- `apps/engine-helper/src/engines/` still holds `cursor/`, `muse/`, `opencode/`, `opencode2/` and `fake.ts`; `src/slack/` serves
  `slack/*`. Nothing else in the helper is a separate engine; `textGeneration.ts`, `catalog.ts`, usage limits and
  screen approval serve those four engines.

## When the helper started (observed in code)

The host never probes providers at boot (`crates/goat2-host-core/src/core/host_lifecycle.rs`: "Providers are probed on
demand"). The helper started only through a registered `HelperFactory` (provider probe on the first providers
subscription or `refresh_providers`, sign-in, logout, text generation, a thread) or through the Slack transport slot on
first Slack use (`SlackHelperProcess::spawn`). So "no Node child" means: no `HelperFactory` registered for any of the three
engines and a native Slack transport factory. On the baseline a Dev app (`GOAT2_ENGINE_HELPER_ENTRY` set) or a server
install (helper shipped beside the host, `HelperLaunch::from_env`) registered helper factories for all three, so opening
the provider list started up to three Node helpers.

## Decisions

- **One parser.** `goat2_engine_api::native_switch::native_selected`: unset, empty, non-UTF-8 or any other value selects the
  native driver; `0`, `false`, `no`, `off` (any case, trimmed) select the helper. Every switch goes through it: Cursor
  `native_enabled`, OpenCode `native_switch_value`, Muse `muse_native_selected`, Slack `native_switch_on` (via the
  `goat2_engine_sdk::native_switch` re-export, so `goat2-host-channels` gets no new dependency and `Cargo.lock` is unchanged).
  An unknown value stays native because native is the default; only an explicit off leaves it.
- **No helper resolution when nothing needs it.** `host_selection` / `host_sdk_factories`
  (`crates/goat2-host-engines/src/engine/sdk.rs`), called by `built_in_factories`
  (`crates/goat2-host/src/server/start_support.rs`), runs `HelperLaunch::from_env` only when an engine may run on the
  helper. Slack's `helper_factory_from_env` already returned before resolving the helper when native. The "engine helper
  not configured" log now fires only when an engine is switched off.
- **Cursor without its CLI stays on the helper (review round 1 P1).** The helper's Cursor embeds `@cursor/sdk` and finds
  a credential by itself: `CURSOR_API_KEY`, GOAT's stored browser sign-in, or the Cursor app's macOS Keychain login
  (`apps/engine-helper/src/engines/cursor/index.ts` `resolveCursorKey`). The native driver needs `cursor-agent` and its
  own login. Muse and OpenCode were already CLI-backed under the helper (`muse serve` via `spawnMspConnection`,
  `opencode serve` in `engines/opencode/runtime.ts`), so they have no such gap. Rule: with `GOAT2_CURSOR_NATIVE` unset,
  a host that has a helper and no Cursor CLI (`goat2_engine_cursor::cli_available`: `GOAT2_CURSOR_BIN` set, or a
  runnable `cursor-agent` on the host's hydrated PATH; Windows also `.exe/.cmd/.bat`) keeps Cursor on the helper.
  `=1` forces native, `=0` forces the helper. A host with the CLI runs all three natively and never resolves the
  helper. This deviates from "every real host natively" on machines without `cursor-agent` on purpose: switching those
  users to a driver that reports "not installed" would lose Cursor for them and teach the soak nothing.
  The switch parser is tri-state for this (`native_switch::explicit`).
- **Native engines register with or without the helper** (unchanged from the opt-in drivers), so a host with no helper at
  all now offers Cursor, Muse and OpenCode, and a host with no helper serves Slack.
- **Fake-engine hosts.** `EngineChoice::Fake` registers only the fake Codex engine (unchanged), so test hosts gain no SDK
  engines. Slack starts on every host (`slack_runtime::start`); test hosts now get the native transport factory, which
  does nothing until a Slack connection is configured. `host_status.slackChannel` is therefore true on hosts that had no
  helper; no host test asserted the opposite.
- **Cursor plan mode restored.** The audit found the native factory answered `supports_plan_mode = false` (stale comment:
  "the shared driver hands a flavor the runtime mode only") while the helper answered `true`
  (`crates/goat2-engine-sdk/src/helper/factory.rs`). The shared ACP driver already selects the advertised `plan` session mode
  per turn and restores the prior mode afterwards (`crates/goat2-engine-acp/src/engine/shared_prompt.rs`, `apply_settings`), so
  `CursorFactory::supports_plan_mode` now answers `true`. Without this the flip would have removed Cursor plan mode by default.
- **Tests that mean the helper say so.** Host-core registry tests (`screen_driver_tests.rs`, `context_screen_tests.rs`) now
  check both registrations explicitly (`NativeEngines::ALL` and `NativeEngines::NONE`) instead of reading the process
  environment; `NativeEngines` lost its `Default` derive (all-false read as "default" and now means "all on the helper").
  `crates/goat2-engine-sdk/tests/helper_*.rs`, `text_generation.rs`, the Slack parity harness and `tui_tests.rs` build
  `HelperFactory` / `HelperLaunch` directly and do not read the switches, so they keep testing the helper path unchanged.
- **Delegation.** The deletion inventory was a gpt-6.1-terra (high) research task (read-only); its blocker list was
  checked against the code here (Cursor plan mode confirmed and fixed; the other rows below).

## Work

- `6f32d66430` RED tests.
- `56e551e3b6` default on, shared parser, lazy helper resolution, Cursor plan mode, explicit helper/native registry tests.
- Review round 1 fixes: Cursor without its CLI stays on the helper; the Slack env test runs on a current-thread runtime;
  one-line clippy fix in `crates/goat2-host-cua/src/gate_log.rs` (a `test-support` fixture's `unwrap` failed
  `-D warnings` for every `--all-targets` lint of a crate that enables that feature; unrelated to the helper, it blocked
  the clippy gate).

## RED first (observed on `6f32d66430` with only the additive `needs_helper`/`helper_launch_for` helpers, Linux)

- `goat2-host-channels --test native_default_slack`: failed, "the default Slack transport started the engine helper"
  (recording `node` script ran once).
- `goat2-host-engines --test native_default`: failed, env unset gave `NativeEngines { cursor: false, muse: false, opencode: false }`.
- `goat2-engine-cursor --test acp plan_mode_is_offered_and_selects_cursors_plan_session_mode_per_turn`: failed on
  `supports_plan_mode`.
- The four parser unit tests (Cursor, OpenCode, Muse, Slack) failed on the unset/default case.
- `goat2-host` `server::tests::the_real_engine_registers_codex_claude_and_the_acp_drivers` now expects Cursor, Muse and
  OpenCode with no helper configured (default env).

The behavioral tests use a shell script as `node` that appends a line per start: with every switch unset, the helper
configured and a Cursor program named, `host_sdk_factories` never calls the helper resolver, and probing Cursor, Muse and
OpenCode (PATH emptied so native probes end at "not installed") and starting the Slack transport leave the record empty;
with one switch at `0`/`off`/`false` (Slack: `0/false/off/no`) only that engine starts the helper, and with that switch
off and no helper the engine is not registered (Slack: unavailable). With no Cursor CLI and switches unset, only Cursor
starts the helper; with no helper too, or with `GOAT2_CURSOR_NATIVE=1`, Cursor stays native.

## Remaining callers of apps/engine-helper (audit at `56e551e3b6`)

| Area | Where | What it does | EH-2 action |
|---|---|---|---|
| Switches | `crates/goat2-engine-api/src/native_switch.rs`, `crates/goat2-engine-cursor/src/lib.rs` (`NATIVE_SWITCH_ENV`), `crates/goat2-engine-opencode/src/lib.rs`, `crates/goat2-host-engines/src/engine/sdk.rs` (`MUSE_NATIVE_ENV`, `NativeEngines`, `helper_launch_for`), `crates/goat2-host-channels/src/slack_bridge.rs` (`SLACK_NATIVE_ENV`) | the `=0` escape hatch | delete the switches, `NativeEngines`, `helper_launch_for` and `native_switch`; register the native factories unconditionally |
| Host registration | `crates/goat2-host/src/server/start_support.rs` (`built_in_factories`), `sdk.rs` `sdk_factories*` helper branch | the only place a host builds `HelperFactory` | drop the helper argument and branch; keep the attachment resolver and Pi/OmO |
| Slack transport | `crates/goat2-host-channels/src/slack_helper.rs` (`SlackHelperProcess`), helper half of `slack_bridge.rs` `helper_factory_from_env`, the "switched to the engine helper" messages in `slack_bridge.rs` and `crates/goat2-host-core/src/channels/slack_runtime/command.rs` | Node child serving `slack/*` | delete `SlackHelperProcess`; keep the `SlackTransport` seam, `SlackBridgeEvent`, `TransportSlot` (move them out of `slack_helper.rs`); `serves()` becomes always true |
| Supervisor | `crates/goat2-engine-sdk/src/helper.rs` (`HelperEngine`, `HelperLaunch`, `HelperFactory`), `helper/{factory,session,auth}.rs` | Node child lifecycle, JSONL protocol, helper sign-in | delete |
| Shared pieces under helper names | `helper.rs` `AttachmentResolver` (used by native Muse, OpenCode, Pi/OmO, host), `helper/translator.rs` and `helper_redaction.rs` (used by native Muse `muse/session/start.rs`; redaction by OpenCode `sink.rs`, `factory.rs`), `capabilities::for_driver`, `catalog.rs` | still needed | move to neutral modules first, then delete the rest |
| Rust tests needing Node + the helper | `crates/goat2-engine-sdk/tests/helper_{fake,cursor,muse,opencode,opencode2,opencode_attachment,send_gate,withdraw_memory,redaction,output_limit,child_node_options}.rs`, `text_generation.rs` (helper cases), `src/helper/{launch_tests,auth_tests}.rs`, `src/terminal.rs` (helper terminal resume), `src/process_spawn_safety_tests.rs` (env name only), `crates/goat2-host-core/src/terminal/tui_tests.rs` (Muse `HelperFactory`), the helper halves of `screen_driver_tests.rs` / `context_screen_tests.rs`, `crates/goat2-host-channels/src/slack_native/tests/parity.rs` + `parity_harness.ts` (native vs helper side by side), `crates/goat2-host-channels/tests/native_default_slack.rs` and `crates/goat2-host-engines/tests/native_default.rs` (fallback halves) | helper behavior and native/helper parity | port any regression a native suite lacks (check send gate, withdraw memory, redaction, output limit per driver), then delete; turn the Slack parity run into recorded goldens before deleting the harness |
| Env scrub | `crates/goat2-engine-api/src/process.rs` (`HOST_RUNTIME_ENV_KEYS` `GOAT2_ENGINE_HELPER_{ENTRY,NODE,RUN_AS_NODE}` and its test), `bundled_helper_entry(.., "engine-helper")` test, `crates/goat2-parity/src/goat2_runner.rs`, `crates/goat2-engine-claude/src/launch/host_identity_tests.rs`, `crates/goat2-engine-claude/tests/launch.rs`, `crates/goat2-engine-codex/tests/process.rs`, `scripts/test-self-hosting-guards.sh`, `apps/desktop/src/shell/externalLauncher.test.ts` | keeps helper variables out of agents | keep scrubbing the names for one more release (an older app can still set them), then drop |
| Desktop | `apps/desktop/src/backend/engineHelperEnv.ts` (+ `engineHelperEnv.test.ts`, `standaloneHelperRuntime.test.ts`), `apps/desktop/src/main.ts`, `apps/desktop/src/mainReady.ts`, `apps/desktop/src/hostSupervisor.test.ts`, `apps/desktop/src/inspectorGuard.ts` (comment) | sets `GOAT2_ENGINE_HELPER_*` for the packaged helper | delete the module and its wiring; keep the shared Node runtime for forge/browser helpers |
| Packaging | `scripts/stage-engine-helper.sh`, `scripts/build-dev-app.sh` (staging, copy into Resources, signed load check), `scripts/build-goat2-server-archive.sh`, `scripts/release/release-types.ts` (`GOAT2_SERVER_HELPERS`), `crates/goat2-host-service/src/update/server_archive.rs` (`SERVER_HELPERS`, required pieces), `scripts/install-goat2-server.sh`, `.ps1`, `scripts/test-install-goat2-server.sh`, `scripts/verify-electron-fuses.ts` (+ test), `scripts/release/{desktop-fuses,package-mac-release,verify-release-artifacts,windows-nsis-update,standalone-node-policy}.test.ts`, `windows-update-e2e.ts` | ships `resources/engine-helper` in the app and server archive | drop from every bundle; the updater must accept archives without it (and an old updater must accept the new archive: check the required-piece lists of shipped versions); keep historical pre-upgrade fixtures that model real old releases |
| CI | `.github/workflows/goat2-release.yml` and `goat2-windows-release.yml` (stage, Windows load check, uninstall assertion); `ci.yml` builds and tests it only through `pnpm -r` | builds, tests and ships the helper | remove staging and load checks; keep uninstall checks for old installs if still needed |
| Ratchets and selection | `scripts/lib/ratchet-source.ts`, `scripts/lib/os-side-effect-allowlist.ts` (Cursor keychain), `scripts/lib/ratchet-windows-spawns.ts`, `scripts/unwired-seams-baseline.json`, `scripts/ci-select-rust-crates.py` (+ `.test.py`), `scripts/lane-merge.sh` + `scripts/test-lane-merge.sh` | entries for helper files | remove with the files |
| Docs | `README.md` (engines, Node helpers table), `docs/structure/00_map.md`, `10_processes.md`, `docs/security-notes.md`, `apps/engine-helper/PROTOCOL.md`, crate docs and `Cargo.toml` descriptions of `goat2-engine-sdk`, `goat2-engine-cursor`, `goat2-engine-opencode`, port-provenance comments in native drivers | describe the helper | update current-behavior docs; keep provenance comments that cite the TS source by path and commit |
| Workspace | `apps/engine-helper/**`, `pnpm-lock.yaml` importer | the package | delete; regenerate the lockfile |

The full textual index (303 files) from the audit task stays in the lane's scratch folder and is not committed; rerun
`rg -n -i 'engine-helper|engine_helper|engine helper|GOAT2_ENGINE_HELPER|HelperLaunch|HelperFactory|HelperEngine|helper_redaction'`
on the EH-2 base to regenerate it.

## Cutover plan

1. **EH-1 (this branch).** Native default for all four; `=0` fallback; Cursor plan mode.
2. **Soak.** One Nightly cycle on macOS, Linux and Windows plus 3OS `ci:full`: Slack Socket Mode with a real workspace,
   Cursor via `cursor-agent acp` (sign-in, models, plan turn), Muse via `muse serve`, OpenCode 1.x and 2.x (owned and
   external server). Watch for users who set `=0`.
3. **EH-2.** Delete every row above in one PR once the blockers below are closed.

## Open (EH-2 deletion blockers and residuals)

- B1: **Cursor needs the CLI.** The helper embedded `@cursor/sdk`; the native driver needs `cursor-agent` on PATH or
  `GOAT2_CURSOR_BIN`, and its setup reports `can_install: false` like the helper's. EH-1 keeps CLI-less hosts on the
  helper; EH-2 needs an install path or onboarding before that rule and the helper go.
- B2: **Cursor sign-in source.** The helper used `CURSOR_API_KEY`, GOAT's stored browser sign-in
  (`<data dir>/provider-auth/<instance>/cursor.json`) and the Cursor app's macOS Keychain login; native uses
  `cursor-agent login` and `CURSOR_API_KEY`. A user with the CLI who signed in only through GOAT signs in once more on the
  default. Native account usage limits need `CURSOR_API_KEY` (`crates/goat2-engine-cursor/src/usage.rs`); the helper also
  read them with browser and Keychain credentials (`engines/cursor/usageLimits.ts`): review round 1 P2, fix forward.
- B3: **Server archive compatibility.** `server_archive.rs` and the installers require `engine-helper/*` pieces; shipped updaters
  will refuse an archive without them unless the list changes a release ahead.
- B4: Cross-OS: NOT RUN on macOS and Windows on this branch (see Verification).
- Residual: the shared ACP driver has no `withdraw_memory` override; Cursor's unsent first-prompt preamble is replaced only by
  the host's session restart after a memory withdrawal (the same as Grok and fx). The helper rewrote the pending preamble.
- Residual: Slack is now served on hosts with no engine helper at all (a host run from a checkout without
  `GOAT2_ENGINE_HELPER_ENTRY`, test hosts), so `host_status.slackChannel` turns true there. Packaged apps and server
  installs already had a helper (set by the app, or shipped beside the host) and served Slack before.

## Verification

Pending: filled in from the exact head.
- Residual (review round 1 P2): Cursor answers `supports_plan_mode = true` without knowing the agent's modes, as the
  helper did; an agent that advertises no `plan` mode refuses the Plan turn with "This ACP agent does not advertise a Plan
  session mode." (`shared_prompt.rs`), failing closed.
