# Engine helper retirement (Node Exit EH-1)

## Goal

Run Slack, Muse and OpenCode (1.x and 2.x) on their native Rust drivers by default, so a host never starts the Node
process `apps/engine-helper` for them; keep `=0` as a one-cycle escape hatch for the 3OS soak; keep Cursor on the helper by
default until its native driver reaches parity (owner decision 2026-12-11, option A); and list every remaining reference
to the helper so EH-2 can retire the Slack, Muse and OpenCode parts at once and Cursor right after.

## Baseline

- `origin/goat2` `a0c7543f81` (2026-12-11), after the native drivers landed opt-in: Slack #5132 (`GOAT2_SLACK_NATIVE`), Cursor
  #5135 + #5150 (`GOAT2_CURSOR_NATIVE`), Muse #5153 (`GOAT2_MUSE_NATIVE`), OpenCode 1.x/2.x #5162 (`GOAT2_OPENCODE_NATIVE`).
- Branch `goat2_eh1-native-default`.
- Before this branch the four switches were opt-in with four different parsers: Cursor took `1/true/yes/on`, Slack
  `1/true`, Muse and OpenCode exactly `1`.
- `apps/engine-helper/src/engines/` holds `cursor/`, `muse/`, `opencode/`, `opencode2/` and `fake.ts`; `src/slack/` serves `slack/*`.
  `textGeneration.ts`, `catalog.ts`, usage limits and screen approval serve those engines; nothing else in the helper is a
  separate engine.

## When the helper starts (observed in code)

The host never probes providers at boot (`crates/goat2-host-core/src/core/host_lifecycle.rs`: "Providers are probed on
demand"). The helper starts only through a registered `HelperFactory` (provider probe on the first providers subscription
or `refresh_providers`, sign-in, logout, text generation, a thread) or through the Slack transport slot on first Slack use
(`SlackHelperProcess::spawn`). On the baseline a Dev app (`GOAT2_ENGINE_HELPER_ENTRY`) or a server install (helper shipped
beside the host, `HelperLaunch::from_env`) registered helper factories for Cursor, Muse and OpenCode, so opening the provider
list started up to three Node helpers. On this branch's default only Cursor can start it.

## Decisions

- **One parser.** `goat2_engine_api::native_switch`: `explicit` returns `Some(true)` for `1/true/yes/on`, `Some(false)` for
  `0/false/no/off` (any case, trimmed), None otherwise; `native_selected` is "not an explicit off". Every switch goes through
  it: Cursor `native_enabled`/`native_choice_from_env`, OpenCode `native_switch_value`, Muse `muse_native_selected`, Slack
  `native_switch_on` (via the `goat2_engine_sdk::native_switch` re-export, so `goat2-host-channels` gets no new dependency and
  `Cargo.lock` is unchanged).
- **Slack, Muse, OpenCode: native unless `=0`.** Measured on this branch (a throwaway test comparing both registrations):
  static capabilities, `screen_approval_identity`, `send_gate_support` and `setup()` are identical for Muse and OpenCode, and
  the helper's Muse and OpenCode were already CLI-backed (`muse serve` via `spawnMspConnection`, `opencode serve` in
  `engines/opencode/runtime.ts`), so the flip moves no user off a working setup.
- **Cursor: helper by default where there is one (option A).** `host_selection` (`crates/goat2-host-engines/src/engine/sdk.rs`): with
  `GOAT2_CURSOR_NATIVE` unset Cursor runs on the helper when the host has one and natively when it has none; `=1` forces native,
  `=0` forces the helper. Reason: the parity checklist below. Review round 1 and 2 (P1) found the sign-in loss; the
  explicit native/helper registry tests found the screen identity loss.
- **No helper resolution when nothing needs it.** `host_sdk_factories`, called by `built_in_factories`
  (`crates/goat2-host/src/server/start_support.rs`), runs `HelperLaunch::from_env` only when an engine may run on the helper (Cursor
  unset, or a switch at `0`). Slack's `helper_factory_from_env` returns the native factory before resolving a helper.
- **Native engines register with or without the helper**, so a host with no helper at all offers all three and serves Slack.
- **Fake-engine hosts.** `EngineChoice::Fake` registers only the fake Codex engine (unchanged). Slack starts on every host
  (`slack_runtime::start`); test hosts now get the native transport factory, which does nothing until a Slack connection is
  configured.
- **Cursor plan mode restored.** The native factory answered `supports_plan_mode = false` behind a stale comment, while the helper
  answered `true`. The shared ACP driver selects the advertised `plan` session mode per turn and restores the prior mode afterwards
  (`crates/goat2-engine-acp/src/engine/shared_prompt.rs` `apply_settings`), so `CursorFactory::supports_plan_mode` now answers `true`
  (fixture test in `crates/goat2-engine-cursor/tests/acp.rs`). An agent that advertises no plan mode refuses the Plan turn with
  "This ACP agent does not advertise a Plan session mode.", failing closed.
- **Tests that mean the helper say so.** Host-core registry tests (`screen_driver_tests.rs`, `context_screen_tests.rs`) check both
  registrations explicitly (`NativeEngines::ALL` and `NativeEngines::NONE`) instead of reading the process environment, and pin
  native Cursor's missing screen identity. `NativeEngines` lost its `Default` derive (all-false now means "all on the helper").
  `crates/goat2-engine-sdk/tests/helper_*.rs`, `text_generation.rs`, the Slack parity harness and `tui_tests.rs` build
  `HelperFactory` / `HelperLaunch` directly and do not read the switches, so they keep testing the helper path unchanged.
- **Delegation.** The deletion inventory was a gpt-6.1-terra (high) research task; two gpt-6.1-terra (high) review rounds
  ran on the branch.

## Cursor native parity checklist (blocks Cursor's default flip and the Cursor half of EH-2)

Measured on this branch by comparing `sdk_factories_native(.., NativeEngines::ALL)` with `NativeEngines::NONE`, plus reading
`apps/engine-helper/src/engines/cursor/`.

| Item | Helper | Native | Needed |
|---|---|---|---|
| Screen approval identity | true | false (ACP flavor default; `docs/gaps/acp-screen-identity.md`) | record `cursor-agent acp`'s MCP call and permission shapes, turn it on in the Cursor flavor with tests; update the pin in `screen_driver_tests.rs` / `context_screen_tests.rs` |
| Sign-in sources | `CURSOR_API_KEY`, GOAT's stored browser sign-in (`provider-auth/<instance>/cursor.json` or the instance home's `cursor-auth.json`), the Cursor app's macOS Keychain login (`engines/cursor/index.ts` `resolveCursorKey`) | `cursor-agent login` state and `CURSOR_API_KEY` (`crates/goat2-engine-cursor/src/auth.rs`) | migrate or reuse stored GOAT sign-ins; decide the Keychain case |
| Runtime | embedded `@cursor/sdk`, no CLI | needs `cursor-agent` on PATH or `GOAT2_CURSOR_BIN`; setup `can_install: false` | install path or onboarding |
| Account usage limits | API key, browser and Keychain credentials (`engines/cursor/usageLimits.ts`) | API key only (`crates/goat2-engine-cursor/src/usage.rs`) | read usage with the CLI's sign-in |
| Active steering | supported (interrupts tools) | not supported | ACP has no mid-turn input; decide whether queue-only is acceptable |
| Subagents (lifecycle, wait) | supported | not supported | map Cursor subagent events if ACP exposes them |
| Thread / conversation snapshot | readable | not readable | same |
| Plan text streaming, plan delta item ids | yes | no (plans arrive whole via `cursor/create_plan`) | stream if ACP offers deltas |
| Native turn ids | strong | weak | none if weak ids are acceptable |
| Memory withdrawal | rewrites the unsent first-prompt preamble (`withdrawMemory`) | ACP driver default (no-op; the host restarts the session) | port, or accept the restart (Grok and fx behave the same) |

Native Cursor is ahead on: command, file read and file change approvals, structured questions, runtime mode switch in
session.

## Work

- `6f32d66430` RED tests.
- `56e551e3b6` default on, shared parser, lazy helper resolution, Cursor plan mode, explicit helper/native registry tests.
- `87ca3fefc3` this devlog.
- `74b0fc35f8` review round 1: Slack env test on a current-thread runtime (its one-line clippy fix in
  `crates/goat2-host-cua/src/gate_log.rs` was dropped at the merge of `goat2`, which fixed the same fixture its own way).
- `a617980c25` option A: Cursor's default goes to the helper where there is one; the intermediate "native when
  `cursor-agent` is on PATH" rule from `74b0fc35f8` is removed (review round 2 P1: a GOAT-stored sign-in is lost even with the CLI
  present). A final gpt-6.1-terra (high) pre-PR check on it found no P0/P1.
- `f33c34eaac` comments match option A; the host registration test uses the host selection (final check P2s).
- `4d4100ef9e` `goat2-host` back under its line ratchet.
- `77b18748e8` merge of `origin/goat2` (one conflict, `gate_log.rs`, resolved to goat2).
- `dce249449a` merge of `origin/goat2` after #5175 added Cursor's `plan_session_mode` (an advertised plan mode, else `ask`) and its
  tests next to this branch's plan-mode test in `crates/goat2-engine-cursor/tests/acp.rs`; both kept. #5175 left
  `supports_plan_mode` false; this branch's `true` now rests on that hook.

## RED first (observed on `6f32d66430`, Linux)

- `goat2-host-channels --test native_default_slack`: failed, "the default Slack transport started the engine helper"
  (the recording `node` script ran once).
- `goat2-host-engines --test native_default` (first version): failed, env unset gave
  `NativeEngines { cursor: false, muse: false, opencode: false }`.
- `goat2-engine-cursor --test acp plan_mode_is_offered_and_selects_cursors_plan_session_mode_per_turn`: failed on
  `supports_plan_mode`.
- The four parser unit tests (Cursor, OpenCode, Muse, Slack) failed on the unset case.
- The host-core registry tests, made explicit about native vs helper, failed with "cursor must report
  screen_approval_identity() == true": the finding behind option A.

The behavioral tests use a shell script as `node` that appends a line per start. With every switch unset and the helper
configured, probing Muse and OpenCode (PATH emptied so native probes end at "not installed") and starting the Slack
transport leave the record empty, and Cursor's probe starts the helper. With `GOAT2_CURSOR_NATIVE=1` the host never calls the
helper resolver and no probe starts it. With one switch at `0`/`off`/`false` (Slack: `0/false/off/no`) only that engine starts
the helper, and with that switch off and no helper the engine is not registered (Slack: unavailable).

## Remaining callers of apps/engine-helper

"Now" rows go in the EH-2 PR that retires Slack, Muse and OpenCode from the helper; "Cursor" rows wait for the checklist
above; "All" rows go when the last engine leaves.

| Area | Where | What it does | When | EH-2 action |
|---|---|---|---|---|
| Switches | `crates/goat2-engine-api/src/native_switch.rs`; `MUSE_NATIVE_ENV`, `NativeEngines`, `host_selection`, `host_sdk_factories` in `crates/goat2-host-engines/src/engine/sdk.rs`; `NATIVE_SWITCH_ENV` in `crates/goat2-engine-opencode/src/lib.rs` and `crates/goat2-engine-cursor/src/lib.rs`; `SLACK_NATIVE_ENV` in `crates/goat2-host-channels/src/slack_bridge.rs` | the escape hatches and Cursor's default | Now (Slack, Muse, OpenCode), Cursor | delete the three switches and their tests; register Muse and OpenCode natively; Cursor's switch and `host_selection` go with Cursor |
| Host registration | `built_in_factories` (`crates/goat2-host/src/server/start_support.rs`), `sdk_factories*` helper branch (`sdk.rs`) | the only place a host builds `HelperFactory` | Now: drop Muse and OpenCode from the helper loop; All: drop the helper argument | keep the attachment resolver and Pi/OmO |
| Slack transport | `SlackHelperProcess` (`crates/goat2-host-channels/src/slack_helper.rs`), helper half of `helper_factory_from_env`, the "switched to the engine helper" messages in `slack_bridge.rs` and `crates/goat2-host-core/src/channels/slack_runtime/command.rs`, `apps/engine-helper/src/slack/**` and its `server.ts` routes | Node child serving `slack/*` | Now | delete `SlackHelperProcess` and the TS; keep the `SlackTransport` seam, `SlackBridgeEvent`, `TransportSlot` (move them out of `slack_helper.rs`); `serves()` becomes always true |
| Helper engines (TS) | `apps/engine-helper/src/engines/{muse,opencode,opencode2}/**`, their entries in `src/engines.ts`, the Muse/OpenCode branches of `textGeneration.ts`, `catalog.ts`, the SDK packages in `apps/engine-helper/package.json` | the Node engines | Now | delete; `engines/cursor/**` stays until Cursor |
| Supervisor | `HelperEngine`, `HelperLaunch`, `HelperFactory` (`crates/goat2-engine-sdk/src/helper.rs`), `helper/{factory,session,auth}.rs` | Node child lifecycle, JSONL protocol, helper sign-in | Now: drop the Muse and OpenCode variants and their `supports_plan_mode`/credential branches; All: delete | |
| Shared pieces under helper names | `AttachmentResolver` (`helper.rs`; used by native Muse, OpenCode, Pi/OmO, the host), `helper/translator.rs` and `helper_redaction.rs` (native Muse `muse/session/start.rs`; redaction also OpenCode `sink.rs`, `factory.rs`), `capabilities::for_driver`, `catalog.rs` | still needed | before All | move to neutral modules first |
| Rust tests needing Node + the helper | `crates/goat2-engine-sdk/tests/helper_{muse,opencode,opencode2,opencode_attachment}.rs` (Now); `helper_cursor.rs` (Cursor); `helper_{fake,send_gate,withdraw_memory,redaction,output_limit,child_node_options}.rs`, `text_generation.rs` helper cases, `src/helper/{launch_tests,auth_tests}.rs`, `src/terminal.rs` helper terminal resume, `src/process_spawn_safety_tests.rs` (env name) (All); `crates/goat2-host-core/src/terminal/tui_tests.rs` (Muse `HelperFactory`, Now); helper halves of `screen_driver_tests.rs` / `context_screen_tests.rs`; `crates/goat2-host-channels/src/slack_native/tests/parity.rs` + `parity_harness.ts` (Now); fallback halves of `crates/goat2-host-channels/tests/native_default_slack.rs` (Now) and `crates/goat2-host-engines/tests/native_default.rs` | helper behavior and native/helper parity | per row | port any regression a native suite lacks first (send gate, withdraw memory, redaction, output limit per driver); turn the Slack parity run into recorded goldens before deleting the harness |
| Env scrub | `HOST_RUNTIME_ENV_KEYS` `GOAT2_ENGINE_HELPER_{ENTRY,NODE,RUN_AS_NODE}` (`crates/goat2-engine-api/src/process.rs`) and its tests, the `bundled_helper_entry(.., "engine-helper")` test, `crates/goat2-parity/src/goat2_runner.rs`, `crates/goat2-engine-claude/src/launch/host_identity_tests.rs`, `crates/goat2-engine-claude/tests/launch.rs`, `crates/goat2-engine-codex/tests/process.rs`, `scripts/test-self-hosting-guards.sh`, `apps/desktop/src/shell/externalLauncher.test.ts` | keeps helper variables out of agents | after All, plus one release | an older app can still set them |
| Desktop | `apps/desktop/src/backend/engineHelperEnv.ts` (+ `engineHelperEnv.test.ts`, `standaloneHelperRuntime.test.ts`), `apps/desktop/src/main.ts`, `apps/desktop/src/mainReady.ts`, `apps/desktop/src/hostSupervisor.test.ts`, `apps/desktop/src/inspectorGuard.ts` (comment) | sets `GOAT2_ENGINE_HELPER_*` for the packaged helper | All | delete; keep the shared Node runtime for forge/browser helpers |
| Packaging | `scripts/stage-engine-helper.sh`, `scripts/build-dev-app.sh` (staging, copy into Resources, signed load check), `scripts/build-goat2-server-archive.sh`, `GOAT2_SERVER_HELPERS` (`scripts/release/release-types.ts`), `SERVER_HELPERS` and required pieces (`crates/goat2-host-service/src/update/server_archive.rs`), `scripts/install-goat2-server.sh`, `.ps1`, `scripts/test-install-goat2-server.sh`, `scripts/verify-electron-fuses.ts` (+ test), `scripts/release/{desktop-fuses,package-mac-release,verify-release-artifacts,windows-nsis-update,standalone-node-policy}.test.ts`, `windows-update-e2e.ts` | ships `resources/engine-helper` | Now: the budget shrinks (Muse/OpenCode SDKs leave `package.json`); All: drop from every bundle | an old updater must accept the new archive: change the required-piece lists a release ahead; keep historical pre-upgrade fixtures |
| CI | `.github/workflows/goat2-release.yml` and `goat2-windows-release.yml` (stage, Windows load check that names "cursor, opencode, muse", uninstall assertion); `ci.yml` builds and tests it only through `pnpm -r` | builds, tests and ships the helper | Now: load check names Cursor only; All: remove | |
| Ratchets and selection | `scripts/lib/ratchet-source.ts`, `scripts/lib/os-side-effect-allowlist.ts` (Cursor keychain), `scripts/lib/ratchet-windows-spawns.ts` (Cursor keychain), `scripts/unwired-seams-baseline.json` (opencode2 and `items.ts` orphans), `scripts/ci-select-rust-crates.py` (+ `.test.py`), `scripts/lane-merge.sh` + `scripts/test-lane-merge.sh` | entries for helper files | per file | remove with the files |
| Docs | `README.md` (engines, Node helpers table), `docs/structure/00_map.md`, `docs/structure/10_processes.md`, `docs/security-notes.md`, `apps/engine-helper/PROTOCOL.md`, crate docs and `Cargo.toml` descriptions of `goat2-engine-sdk`, `goat2-engine-cursor`, `goat2-engine-opencode`, port-provenance comments in native drivers | describe the helper | per row | update current behavior; keep provenance comments that cite the TS source |
| Workspace | `apps/engine-helper/**`, `pnpm-lock.yaml` importer | the package | All | delete; regenerate the lockfile |

The full textual index (303 files) from the audit task is not committed; regenerate it on the EH-2 base with
`rg -n -i 'engine-helper|engine_helper|engine helper|GOAT2_ENGINE_HELPER|HelperLaunch|HelperFactory|HelperEngine|helper_redaction'`.

## Cutover plan

1. **EH-1 (this branch).** Slack, Muse, OpenCode native by default with `=0`; Cursor on the helper by default, native with `=1`.
2. **Soak.** One Nightly cycle on macOS, Linux and Windows plus 3OS `ci:full`: Slack Socket Mode with a real workspace, Muse via
   `muse serve`, OpenCode 1.x and 2.x (owned and external server); Cursor testers with `GOAT2_CURSOR_NATIVE=1`.
3. **EH-2a.** Delete the "Now" rows: Slack, Muse and OpenCode leave the helper.
4. **EH-2b.** Close the Cursor checklist, flip Cursor, then delete the "Cursor" and "All" rows.

## Open

- B1 (EH-2a): server archive compatibility. `server_archive.rs` and the installers require `engine-helper/*` pieces; until Cursor
  leaves the helper stays shipped, so EH-2a only shrinks it.
- B2 (EH-2b): the Cursor checklist above.
- Residual: Slack is now served on hosts with no engine helper at all (a host run from a checkout without
  `GOAT2_ENGINE_HELPER_ENTRY`, test hosts), so `host_status.slackChannel` turns true there. Packaged apps and server installs
  already had a helper and served Slack before.

## Verification

Observed on Linux (this lane's machine) on `dce249449a`, the second merge of `origin/goat2` (`c8f8ccf5d3`) into the branch
(the commit after it changes only this devlog):

- `cargo fmt --check`: exit 0.
- `cargo clippy -p goat2-engine-api -p goat2-engine-sdk -p goat2-engine-cursor -p goat2-engine-opencode -p goat2-host-engines -p goat2-host-channels -p goat2-host-cua -p goat2-host-core -p goat2-host --all-targets -- -D warnings`: exit 0.
- `cargo test`: `goat2-host-engines` 174 passed; `goat2-host-channels` 151 passed; `goat2-engine-cursor` 44 passed;
  `goat2-engine-sdk` 339 passed; `goat2-engine-opencode` 466 passed, 2 ignored (pre-existing); `goat2-engine-api` 99 passed;
  `goat2-host-core --lib` 1454 passed, 0 failed, 3 ignored; `goat2-host --lib` 108 passed. 0 failed in each.
- `cargo check -p goat2-host --all-targets`: exit 0.
- `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py`: ok, 52 crates, 0 violations.
- `pnpm check:ratchets`: exit 0 (an intermediate head went 25 lines over `goat2-host-src-lines`; the branch now removes
  lines net from `crates/goat2-host/src`).
- `pnpm check:parity`: 0 findings. `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Before the merge, on `4d4100ef9e`, two host-core `bot::models` tests ("timed out waiting for: catalog published") failed
  the same way on the untouched baseline `a0c7543f81`; they pass after the merge. Flake seen once, not from this branch:
  `providers::binary_identity::tests::cursor_rejects_grok_symlink_and_grok_version_banner` (writes a script and runs it at
  once) failed in one full-suite run and passed 5 of 5 alone and in every later run.

NOT RUN: macOS and Windows builds and tests of this branch; a packaged Dev app or server install with the new defaults;
live Slack, Muse, OpenCode 1.x/2.x or Cursor (`=1`) sessions; the `goat2-host` integration test binaries (only `--lib` and
the `--all-targets` check); the `apps/engine-helper` TS suite (unchanged); 50-run load proofs of the two new env-mutating
integration tests (each runs one test alone in its own binary, against recording scripts with no deadline to race).
