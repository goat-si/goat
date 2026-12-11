# Node Exit EH-2: delete apps/engine-helper; Cursor native-only

## Goal

Delete the Node engine helper (`apps/engine-helper`) and every caller of it in one PR. Slack, Muse, OpenCode 1.x/2.x
and Cursor run only on their native Rust drivers; the Rust helper supervisor (`HelperEngine`, `HelperLaunch`,
`HelperFactory`) and the four `GOAT2_*_NATIVE` escape hatches are gone; installed hosts from before this change can
still update to it. Scope is the "Remaining callers of apps/engine-helper" table of
[2026-12-11-engine-helper-retirement.md](./2026-12-11-engine-helper-retirement.md) (EH-1, #5177), with Cursor's
checklist closed by [2026-12-11-cursor-native-parity.md](./2026-12-11-cursor-native-parity.md) (#5185).

## Baseline

- `origin/goat2` `1df34f41d4` (#5185, after #5177 and #5166), merged forward to `9613e0d610` (#5194) before verification.
- Class C4: a public crate API goes (`goat2_engine_sdk::{HelperEngine, HelperLaunch, HelperFactory}`), engine routing
  changes, and the server archive contract changes for new releases.

## Decisions

- **Native only, no switch.** `goat2_host_engines::engine::sdk::host_sdk_factories(data_dir)` registers Pi, OmO and the
  native Cursor (`CursorFactory` with the host data dir, so GOAT's stored Cursor sign-ins keep working), Muse and
  OpenCode on every real host. `NativeEngines`, `host_selection`, `MUSE_NATIVE_ENV`, Cursor's and OpenCode's switch
  functions, Slack's `SLACK_NATIVE_ENV` and `goat2_engine_api::native_switch` are deleted. Fake-engine hosts still
  register only the fake Codex engine.
- **Retired switches are refused, as forge Step 6B does.** `goat2_engine_api::retired_switch::check` reads
  `GOAT2_{SLACK,CURSOR,MUSE,OPENCODE}_NATIVE` with 6B's rule (`goat2-host-forge` `forge::native::selection`, #5188): unset,
  blank, `1`, `on`, `true`, `yes`, `all` keep the native driver; `0`, `off`, `false`, `no`, `helper`, `none` asked for the
  removed helper and any other value is one GOAT does not read, and both are refused loudly with a migration message that
  names the variable, never its value. The host logs every refusal at start (`built_in_factories`,
  `crates/goat2-host/src/server/start_support.rs`); a refused Cursor, Muse or OpenCode is registered behind
  `RetiredSwitch` (`crates/goat2-host-engines/src/engine/sdk.rs`), which keeps its capabilities and setup so the provider
  list still shows it and answers every probe and session with `engine unavailable: GOAT2_..._NATIVE asks for the Node
  engine helper, which was removed; unset it (...)`; a refused Slack switch makes the transport factory refuse every start
  with the same message (`slack_factory_checked`, called from `crates/goat2-host-core/src/channels/slack_runtime.rs`). Only
  the engine whose switch is refused is affected. `yes`/`no` join 6B's words because the EH-1 parser accepted them.
  (An earlier commit on this branch ignored the switches with a warning; it was written before #5188 landed and replaced
  once 6B fixed the pattern.)
- **Env scrub keeps the old names for one release.** `HOST_RUNTIME_ENV_KEYS` (`crates/goat2-engine-api/src/process.rs`)
  still strips `GOAT2_ENGINE_HELPER_{ENTRY,NODE,RUN_AS_NODE}` and `GOAT2_HELPER_CHILD_NODE_OPTIONS` from agents, and the
  tests that name them stay: an older desktop app can still set them for a host it starts. Remove with the stand-ins below.
- **Shared pieces moved to neutral modules.** `AttachmentResolver` is `goat2_engine_sdk::attachments` (re-exported at
  the crate root), the Muse translator is `goat2_engine_sdk::translator` (crate-private), and the event redaction is
  `goat2_engine_sdk::event_redaction` with `EngineEventRedactor` / `EngineRedaction` (was `helper_redaction`,
  `HelperEventRedactor` / `HelperRedaction`). `jsonl.rs` stays: Pi and Muse use it.
- **Slack transport seam kept.** `SlackHelperProcess` is deleted; `SlackTransport`, `SlackBridgeEvent`,
  `SlackTransportError` and `TransportSlot` live in `goat2_host_channels::slack_transport`. The transport factory always
  returns the native transport. `goat2-host-channels` drops its `goat2-engine-sdk` dependency.
- **Slack parity harness became goldens.** `slack_native/tests/parity.rs` compared the native transport with the Node
  helper through `parity_harness.ts`. Before deleting the harness the four parity scenarios were run on the base against
  both sides (they passed), and the helper's transcripts were saved as `golden_{posts,socket,tokens,tools}.json`; the
  native transport is now checked against them, with clock and random fields normalized.
- **Updater compatibility (as #5166).** Hosts and installers from before EH-2 require `engine-helper/package.json`,
  `engine-helper/dist/main.js` and `engine-helper/node_modules/` in a server archive (`server_archive.rs`
  `SERVER_HELPERS` at `1df34f41d4`, `install-goat2-server.sh`, `install-goat2-server.ps1`). `LEGACY_ENGINE_HELPER_ENTRIES`
  (`scripts/release/server-archive-layout.ts`) joins `legacyUpdateCompatEntries` for every target;
  `writeLegacyEngineHelperStandIns` (`package-platform-release.ts`, called from `package-mac-release.ts` too) writes a
  retired `package.json`, a `dist/main.js` that prints a retirement note and exits 1, and `node_modules/.retired`; the
  release verifier requires them. `GOAT2_SERVER_HELPERS`, `server_archive.rs` `SERVER_HELPERS` and both installers list
  only `forge-helper` now, so new hosts do not require the stand-ins. Updater test
  `update_accepts_old_and_new_archives_across_engine_helper_retirement` installs an old archive with the helper, then a new
  one without it. Remove the stand-ins (and the env scrub names above) once no supported host predates EH-2.
- **Packaging and CI.** `scripts/stage-engine-helper.sh` is deleted; `build-dev-app.sh`, `build-goat2-server-archive.sh`,
  the release workflows (staging, the Windows "cursor, opencode, muse" load check, the uninstall assertion) and the desktop
  shell (`engineHelperEnv.ts`, its startup log line) no longer stage, ship or point at it. The bundled Node runtime still
  ships (see the 6B merge below). `pnpm-lock.yaml` lost the helper importer and the two `@opencode/*>effect` overrides only it needed.
- **Not edited.** `apps/forge-helper/**`, `packages/v1/source-control-*` and `scripts/stage-forge-helper.sh` on the EH-2 base (forge Step
  6B, another lane, then deleted them in #5188; the merge took its side).
  `crates/goat2-engine-acp/**` is byte-identical to `origin/goat2` (owner: the Grok Build / Cursor unified probe, slot
  and sign-in files stay untouched; `git diff origin/goat2 HEAD -- crates/goat2-engine-acp` is empty). `docs/structure/` is owner-only (`docs/lanes/PART1.md`); the rows are listed under Open.
  `apps/mobile` keeps a library fixture string naming `engine-helper`. `docs/PROVENANCE.md` keeps its engine-helper lift
  rows as history, with a note at the P2-S section; dated devlogs, lane briefs and backlog keep their mentions; native
  driver module docs keep citing the TS files they port.
- **Delegation.** Three gpt-6.1-terra (high) implementation slices in their own worktrees with disjoint files: W1 Rust
  engines (one pass stopped after the shared-module move because removing `HelperLaunch` broke the Slack crate it did not
  own; a second pass, W1b, finished on top of W2), W2 Slack, W3 packaging/updater/desktop/CI/docs. The lead merged them,
  added the retired-switch refusal (forge Step 6B's rule), removed an unused `slack_helper` alias W2 left in `goat2-host-core`, and fixed the
  remaining comments.

## Merge with forge Step 6B (#5188)

#5188 retired the forge helper in parallel, so after both no Node helper ships at all. The merge keeps both sets of
retired-helper stand-ins (`LEGACY_ENGINE_HELPER_ENTRIES` and `LEGACY_FORGE_HELPER_ENTRIES` in every server archive, both
writers in `package-platform-release.ts` and `package-mac-release.ts`), and empties the lists of live helpers:
`GOAT2_SERVER_HELPERS = []` (release-types.ts), no helper loop in `server_archive.rs` `required_entries`, no helper pieces
in either installer, and `BUNDLED_NODE_HELPERS = []` (`scripts/verify-electron-fuses.ts`; `verifyHelperRuntimes` takes the
helper list as a parameter, so its tests check the RunAsNode rule on a stand-in `example-helper` and that retired helper
folders are not audited). The desktop shell no longer starts any helper: `helperNodeRuntime.ts` and
`standaloneHelperRuntime.test.ts` are deleted with their last users. Tests that used a helper as their example piece now
use a bundled folder that still ships: the updater's whole-tree test (`node/LICENSE`, `node/bin/extra.js`), the installer
test (`herdr-core/LICENSE`, `node/LICENSE`), and the packaging tests' link-free and escape checks (the bundled Node
runtime's `node_modules`, which goes through the same `copyLinkFreeHelperTree`). The bundled Node runtime itself still
ships; whether it has a remaining user is left to the Node Exit lane.

## Native coverage of the deleted helper tests

`crates/goat2-engine-sdk/tests/helper_*.rs` pinned behaviors of the helper path. Where each native driver pins the same
behavior (W1b audit, checked against the tree):

| Behavior | Cursor (ACP driver) | Muse | OpenCode |
|---|---|---|---|
| Send gate | `goat2-engine-acp/tests/send_gate.rs` | `goat2-engine-sdk/tests/muse_native_session.rs` | `goat2-engine-opencode/src/session_tests.rs` |
| Memory withdrawal | ACP default: no in-place rewrite, the host restarts the session (as Grok and fx) | `muse_native_session.rs` | `v1/session/tests/turns.rs`, `v2/session/policy_tests.rs` |
| Redaction | `goat2-engine-acp/src/items/tests.rs` | `muse_native_redaction.rs` | `v1/session/tests/turns.rs`, `v2/session/redaction_tests.rs` |
| Output bound | `goat2-engine-acp/src/items/tests.rs` | `src/muse/items.rs` | `v2/project_tests.rs`, new `v1/project_tests.rs` `oversized_tool_output_is_omitted` |

The one gap with an implementation behind it (OpenCode 1.x's oversized tool output) got a ported test. Cursor's in-place
memory withdrawal has no native implementation (an EH-1 checklist row accepted the restart); no test was invented for it.
`helper_child_node_options.rs` tested the Node child itself and has no native counterpart.

## Cursor without the CLI (review P1)

The helper embedded `@cursor/sdk`; native Cursor runs `cursor-agent`. A person who used Cursor only through GOAT and
never installed the CLI sees Cursor as not installed after this upgrade. What they get:

- macOS and Linux: Settings > Providers offers Install for Cursor. Native Cursor's own `setup().can_install` is false, so
  the production host adds its install recipe (`crates/goat2-host-engines/src/providers/install_recipes.rs`, Cursor's
  `https://cursor.com/install`). Read on 2026-12-11, that script (build `2026.12.10-bbb5732`) links both
  `~/.local/bin/agent` and `~/.local/bin/cursor-agent`, the program native Cursor runs (`args::DEFAULT_PROGRAM`).
- Every OS: native Cursor's setup carries `documentation_url` `https://cursor.com/cli` (`goat2_engine_cursor::INSTALL_DOCS_URL`,
  Cursor's CLI page; `cursor.com/docs/cli/installation` now redirects off Cursor's site), which the provider settings show
  when setup is needed, and the probe's "not installed" message names the installer page (and the in-app Install on macOS
  and Linux only). Test: `tests/acp.rs` `probe` case (fails on the old message).
- Windows: no in-app install (the recipes are POSIX scripts). `goat2_engine_api::windows_installs` does not list
  Cursor's PowerShell install folder because its executable layout was not read from the installer; a host started before
  the install finds `cursor-agent` after it restarts with the new PATH.

Stored GOAT browser sign-ins keep working without a new login (#5185 `stored_sign_in`); only the CLI is new.

## Verification

Observed on Linux (lidge) on `080d67eb66`, the merge of `origin/goat2` `3a26fb4495` (#5188) into the branch; the commit after
it changes only `RetiredSwitch` (sign-in and text generation answer the refusal, review round 2 P2) and this devlog, and was
checked with `cargo clippy -p goat2-host-engines --all-targets -- -D warnings` (clean) and `cargo test -p goat2-host-engines`
(168 passed, 0 failed).

- `cargo fmt --all --check`: exit 0.
- `cargo clippy -p goat2-engine-api -p goat2-engine-sdk -p goat2-engine-cursor -p goat2-engine-opencode -p goat2-host-engines
  -p goat2-host-channels -p goat2-host-core -p goat2-host -p goat2-host-service -p goat2-host-mcp-dispatch --all-targets --
  -D warnings`: exit 0 (`goat2-host-mcp-dispatch` holds the screen registry tests #5179 moved out of host-core).
- `cargo check --workspace --locked`: exit 0.
- `cargo test --no-fail-fast -p goat2-engine-api -p goat2-engine-sdk -p goat2-engine-cursor -p goat2-engine-opencode
  -p goat2-host-engines -p goat2-host-channels -p goat2-host-service`: 47 test binaries, 1848 passed, 0 failed, 3 ignored (two
  live OpenCode tests, one live fleet test).
- `cargo test -p goat2-host-core --lib`: 934 passed, 0 failed, 2 ignored. `cargo test -p goat2-host --lib`: 108 passed, 0 failed.
- `cargo test --no-fail-fast -p goat2-host-mcp-dispatch`: 517 passed, 2 failed, 1 ignored; the 2 are the
  `screen::headless_browser_host_tests` below (same on the base). The registry pins W1 changed pass:
  `context_screen_tests::screen_capable_multi_engine_parity` there, `screen_driver_tests::only_engines_with_trustworthy_approval_identity_get_screen`
  and `production_engines_declare_their_send_gate_support` in host-core.
- `pnpm install --frozen-lockfile`, `pnpm -r typecheck`: exit 0. `pnpm check:ratchets`: exit 0 (`ts-orphan-exports-and-stubs`
  improved to 260 of 264; the lowerable line ratchets come from other lanes' merged work, so `scripts/ratchets.json` is
  unchanged). `pnpm check:parity`: 0 findings. `pnpm check:i18n`: 0 new. `python3 scripts/v1-lift.py --check`: 0 problems.
- `python3 scripts/check-layers.py --manifests` (the brief's `scripts/check-layers.mjs` does not exist; this is the repo's layer
  gate): 53 crates, 0 violations. `node --experimental-strip-types scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `node --test scripts/verify-electron-fuses.test.ts scripts/release/*.test.ts`: 220 tests, 212 passed, 0 failed, 8 skipped.
  `bash scripts/test-install-goat2-server.sh`: passed. `python3 scripts/ci-select-rust-crates.test.py`: 14 passed.
  `bash scripts/test-self-hosting-guards.sh`: passed.
- `apps/desktop` `node --test 'src/**/*.test.ts'`: 1517 tests, 1507 passed, 5 failed, 5 skipped; all 5 failures are in
  `src/updates/applyVerifiedUpdate.test.ts` (below).

Failures that are the same on the base `1df34f41d4` (checked there, not caused by this branch):

- `apps/desktop` `node --test src/updates/applyVerifiedUpdate.test.ts`: 37 passed, 5 failed on both (`:813`, atomic exchange on Linux).
- `bash scripts/test-lane-merge.sh`: 48 failures on both.
- `screen::headless_browser_host_tests` (in `goat2-host-core` on the base, `goat2-host-mcp-dispatch` after #5179): 2 of 10 fail at
  `:137` and `:508` with this machine's browser.

Flake seen once: `goat2-host-service` `ssh::host_prepare::upgrade_tests::pen_route_closing_during_activation_waits_for_the_new_version`
failed its 5 s health deadline while pnpm typecheck ran beside it, then passed 5 of 5 alone and in both later full runs; this branch
does not touch `ssh/`.

Review: two independent gpt-6.1-terra (high) read-only rounds. Round 1 (`ca5d93c8f3`): one P1 (Cursor users without
`cursor-agent`), fixed above; its P2 (the new updater test runs the new updater only) is covered from the other side by
`package-mac-release.test.ts` `PRE_SPEECH_WORKER_UPDATER_{LINUX,DARWIN}`, an old updater's required list with the engine-helper
entries that the new archives must satisfy; no old host binary was run. Round 2 (`080d67eb66`, after the 6B merge and the
refusal rule): 0 P0/P1; its P2 (a refused engine advertised sign-in) is fixed in the next commit.

NOT RUN: macOS and Windows builds and tests (CI); a packaged Dev app or a server archive built and installed from this branch;
an update from a real pre-EH-2 or pre-6B host binary; live Slack, Muse, OpenCode 1.x/2.x or Cursor sessions; the in-app Cursor
install against Cursor's live installer; Windows PowerShell installer runtime; red-first runs of the updater retirement test and of
the host-start refusal log line (`retired_switch`, `RetiredSwitch` and `slack_factory_checked` have unit and integration tests).

## Open

- Owner (`docs/structure/`, owner-only): `00_map.md` rows for `crates/goat2-engine-sdk` (line 32: "over `apps/engine-helper`"),
  `apps/engine-helper` (line 36: delete); `10_processes.md` line 75 (Cursor, OpenCode, Muse threads run one engine-helper Node process per
  thread): now one native driver process per thread (`cursor-agent acp`, `opencode serve`, `muse serve`).
- Remove `LEGACY_ENGINE_HELPER_ENTRIES` (and, with 6B, `LEGACY_FORGE_HELPER_ENTRIES`) stand-ins and the `GOAT2_ENGINE_HELPER_*` / `GOAT2_HELPER_CHILD_NODE_OPTIONS` scrub names
  once no supported host predates EH-2; remove `retired_switch` and `RetiredSwitch` with them.
- `goat2_engine_api::process::bundled_helper_entry` has no caller left after 6B and EH-2 (the bundled Node runtime still
  ships); retire it with the runtime's last user.
- Windows Cursor: list Cursor's PowerShell install folder in `windows_installs` once its layout is read from the installer.
