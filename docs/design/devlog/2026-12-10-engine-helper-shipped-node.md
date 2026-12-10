# Engine helper off the app's binary: shipped Node runtime for the RunAsNode fuse

## Goal
Let GOAT 2 turn the Electron RunAsNode fuse off (7 of 7 fuses locked) by moving apps/engine-helper (Cursor,
OpenCode 1 and 2, Muse and the Slack sidecars) off the app's own binary in run-as-node mode. The forge, browser and
speech helpers belong to other lanes.

## Baseline & audit evidence
Baseline origin/goat2 3b438ace71 (2026-12-10). Independent read-only audit: one Terra xhigh research task.

- Observed: the packaged app starts the helper as `<app binary>` with `ELECTRON_RUN_AS_NODE=1`
  (apps/desktop/src/backend/engineHelperEnv.ts, goat2-engine-sdk `HelperLaunch::from_parts`). A server install
  already ships a pinned Node beside goat2-host (`node/bin/node`, Windows `node\node.exe`;
  goat2-engine-api `process::bundled_node`, scripts/release/fetch-server-runtime.ts), but that lookup ran only when no
  entry was named, and the desktop app always names one.
- Inventory of what the helper serves and who calls it:

  | Surface | Production caller | Needs Node? | Verdict |
  |---|---|---|---|
  | engine methods (initialize, auth.*, probe, generate_text, turn.*, session.*, request.answer, shutdown) | crates/goat2-engine-sdk/src/helper/{factory,session,auth}.rs | yes: vendor SDKs (@cursor/sdk loads chunks and a native platform package, @muse-code/sdk, @opencode-ai/sdk, @opencode/client) | stays in Node |
  | slack/* (Socket Mode sidecars, Web API calls) | crates/goat2-host-channels/src/slack_bridge.rs, crates/goat2-host-core/src/channels/slack_runtime/* | no: plain fetch and WebSocket | portable to Rust later; deferred, because the Slack channel code is being edited by another lane right now |
  | slack/status, slack/download_file, slack/manifest | none in production (status is used only by a test) | no | left alone for the same reason |
  | speech/status, start, feed, finish, cancel + src/speech/* | none: main.ts never configured a speech bridge and no Rust code sends speech/* | no | dead, removed (local speech runs in apps/speech-helper) |

- Observed: the Slack helper spawn (crates/goat2-host-channels/src/slack_helper.rs) dropped `HelperLaunch.node_args`,
  so that one helper ran without its 1024 MB heap ceiling.
- Inferred: a standalone Node reads `NODE_OPTIONS`; the fused app binary does not (EnableNodeOptionsEnvironmentVariable
  off), so a straight swap would let the host's NODE_OPTIONS (for example a --require) reach the helper's own Node.

## Decisions
- One runtime contract: the packaged app ships Node at `<resources>/node/bin/node` (Windows `node\node.exe`), the
  same layout as a server install. apps/desktop/src/backend/helperNodeRuntime.ts names it; engineHelperEnv.ts sets
  `GOAT2_ENGINE_HELPER_NODE` to it and no `GOAT2_ENGINE_HELPER_RUN_AS_NODE`. A bundle without it keeps the old
  run-as-node launch, so nothing breaks before the runtime ships. The startup log says which runtime the helper uses.
- `HelperLaunch::from_parts`: a named entry with no named Node and no run-as-node finds the Node beside the helper
  (`<root>/<helper>/dist/main.js` -> `<root>/node`). `HelperLaunch::command` builds the one launch both the engine
  and the Slack spawns use (heap ceiling for both).
- NODE_OPTIONS parity: when the desktop app runs the helper on its shipped Node, the host removes NODE_OPTIONS for
  the helper's own Node and carries a value without an inspector request in `GOAT2_HELPER_CHILD_NODE_OPTIONS`;
  apps/engine-helper/src/runtimeEnv.ts puts it back as NODE_OPTIONS for the engines and agents the helper starts.
  The helper's children see what they saw before. A server install is unchanged (its Node keeps reading NODE_OPTIONS).
- Fuse guard: scripts/verify-electron-fuses.ts `verifyHelperRuntimes` fails an app whose RunAsNode fuse is off while
  it carries a helper that still starts on the app's binary (`BUNDLED_NODE_HELPERS`: forge, browser, speech today) or
  the engine helper without the shipped Node. A lane that moves its helper to the shipped Node flips its flag there;
  a lane that removes its helper drops out of the check.

## The release step that turns the fuse off
1. Stage the pinned Node into the app: copy `node/` from `node scripts/release/fetch-server-runtime.ts` output
   (platform and arch of the app) to `Contents/Resources/node/` (Linux and Windows: `resources/node/`), and on macOS
   sign `Contents/Resources/node/bin/node` with hardened runtime and the JIT entitlement the server archive already
   uses (scripts/release/package-mac-release.ts). The engine helper then starts on it with no other change.
2. Set `GOAT2_ELECTRON_RUN_AS_NODE=0` only once forge, browser and speech no longer start on the app's binary;
   until then verify-electron-fuses refuses the build, and build-dev-app.sh still refuses the switch.

## Verification (this branch, lidge, Linux)
- `cargo fmt --check -p goat2-engine-sdk -p goat2-host-channels`: clean.
- `cargo clippy --locked -p goat2-engine-sdk -p goat2-host-channels --all-targets -- -D warnings`: exit 0.
- `cargo test --locked -p goat2-engine-sdk -p goat2-host-channels`: exit 0, no failures (new: 9 launch tests in
  crates/goat2-engine-sdk/src/helper/launch_tests.rs; they failed to compile before the change).
- `node --test` apps/engine-helper (all files): 0 failures; new runtime-env.test.ts 4/4 (missing module before).
- apps/desktop/src/backend/engineHelperEnv.test.ts 5/5; scripts/verify-electron-fuses.test.ts 23/23 (5 new, failed
  before with the missing export).
- `pnpm -r typecheck`: exit 0.
- NOT RUN: scripts/build-dev-app.sh and its signed-app load check (macOS only; this lane runs on Linux). The new
  shipped-Node branch only runs when Resources/node/bin/node exists, which no build stages yet.
- NOT RUN: a packaged app with the fuse off end to end (needs the release step above and the other three helpers moved).
## Review
- Round 1 (Terra xhigh, read-only, HEAD d42bfcd1bc): P1, a `GOAT2_HELPER_CHILD_NODE_OPTIONS` the host itself inherited
  was never removed, so it could reach the helper's children as NODE_OPTIONS past the inspector policy. P2, the
  helper runtime guard ran only for a macOS app given to the CLI. Fixed in 671ca4071e: the carry is a host runtime
  key (crates/goat2-engine-api/src/process.rs) and every helper launch removes it before setting only the vetted
  value (real-spawn test crates/goat2-engine-sdk/tests/helper_child_node_options.rs, which printed the hostile
  `--require` before the fix); scripts/release/desktop-fuses.ts runs the guard for Linux, Windows and macOS releases
  (new case in scripts/release/desktop-fuses.test.ts, red before the change).
- Round 2 (same reviewer, HEAD 671ca4071e): zero P0/P1.
- Final gates on 671ca4071e: fmt, clippy `-D warnings` and `cargo test --locked` for goat2-engine-sdk,
  goat2-engine-api, goat2-host-channels, goat2-engine-claude (exit 0, no failures); apps/engine-helper 651/651;
  `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0 (host-core-src-lines 152076/152090,
  rust-file-lines-over-1000 136/136, scripts/ratchets.json untouched); `node scripts/check-discipline.ts origin/goat2
  HEAD` 0 findings.
