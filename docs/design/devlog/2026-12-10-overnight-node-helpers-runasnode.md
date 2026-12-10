# 2026-12-10 Node helpers and the RunAsNode fuse (overnight lane)

Base: `origin/goat2` `c4a7d510bcb`. Branch: `goat2_overnight-eliminate-node-helpers`. Class C3/C4 (process spawn,
packaging, release layout, a native FFI boundary). Scope guard: no edits to `apps/browser-helper/` or
`crates/goat2-host-screen/src/direct_cdp/` (direct CDP lane), `apps/engine-helper/` or the engine helper launch code
(RunAsNode decoupling lane), `crates/goat2-host-core/src/`, `apps/web/`, `apps/mobile/`, `packages/v1/`,
`scripts/ratchets.json`.

Goal: as few Node helpers as possible, so the desktop app can turn Electron's RunAsNode fuse off (7 of 7 fuses).

## Audit: the four helpers on the base

| helper | size | what it is | RunAsNode today | outcome here |
|---|---|---|---|---|
| `apps/speech-helper` | 446 lines (src + test) | stdio JSONL bridge to the transcribe.cpp C library through a JavaScript FFI | desktop sets `GOAT2_SPEECH_HELPER_RUN_AS_NODE=1` | **removed** (cycle 1) |
| `apps/forge-helper` | 9,316 lines of own src, plus ~45k lines of GOAT 1 source-control code bundled from `packages/v1` | every forge read and write (about 50 methods), provider CLI launching, quota accounting | desktop sets `GOAT2_FORGE_HELPER_RUN_AS_NODE=1` | stays; staged Rust port plan below |
| `apps/engine-helper` | 20,917 lines | engines that exist only as Node SDKs (the cursor, muse, opencode and opencode2 folders under `src/engines`; SDKs pinned in its package.json) | desktop sets `GOAT2_ENGINE_HELPER_RUN_AS_NODE=1` | other lane (standalone Node runtime) |
| `apps/browser-helper` | 14,327 lines | page automation over `playwright-core` | desktop sets `GOAT2_BROWSER_HELPER_RUN_AS_NODE=1` | other lane (direct CDP in Rust) |

Source-control code bundled into forge-helper (non-test `.ts` lines under `packages/v1/source-control-*`): github
17,314; gitlab 7,841; azure-devops 4,624; bitbucket 3,665; core 3,349; gitcafe 3,228; forgejo 2,985; cursor-origin 2,026.

Code that sets `ELECTRON_RUN_AS_NODE` on the base (everything else only scrubs the name from child environments):
`crates/goat2-host-forge/src/forge/helper/process.rs` `spawn`, `crates/goat2-host-speech/src/speech/helper.rs` `load`
(removed here), the engine and browser helper spawners, the signed-app helper probes in `scripts/build-dev-app.sh`, and
`scripts/prove-electron-fuses.ts` (the fuse proof itself). The desktop shell sets the per-helper `*_RUN_AS_NODE`
variables in `apps/desktop/src/backend/*HelperEnv.ts`.

## Cycle 1: speech-helper removed

Pre-build research: the helper only called the C ABI of `libtranscribe` (0.4.1, header hash `f99ad4169374b8f3`)
through a JavaScript FFI; the platform package ships the library, its ggml siblings (macOS links them with
`@loader_path`) and a `contract.json`. `libloading` 0.9.1 was already in `Cargo.lock` (no new crate in the tree). The
host already runs an out-of-process native worker the same way (`goat2-host --memory-embed-worker`).

Build:

- `goat2-host --speech-worker <engine dir>` (`crates/goat2-host-speech/src/speech/worker/`): same JSONL protocol, one
  request at a time, on a 16 MiB thread. `native.rs` checks the contract hash and version, the library version and the
  size and alignment of every struct it passes, then makes the calls the Node binding made (backend init with the
  engine folder, fallback to the default, at least one device; model, session, stream, run). Request lines are capped at
  about 38.5 MB, replies at 1,000,000 bytes. At EOF a worker that loaded a model frees it and ends with `_exit(0)` (the
  Node helper SIGKILLed itself to skip GPU backend teardown).
- The supervisor (`helper.rs`) is unchanged apart from the command: program plus args, no Node-mode variable.
- Discovery: `<host dir>/speech-engine/` (desktop `Contents/Resources/bin`, server archive), else
  `<data dir>/tools/speech-engine/`; `GOAT2_SPEECH_ENGINE_DIR` overrides; the symlink guards are kept.

Receipts (macOS arm64):

- RED: 12 worker tests compiled against stubs, 12 failed; after the implementation 12 passed.
- `cargo test -p goat2-host-speech`: 57 passed, 0 failed (includes a wiring test: the worker command gets the engine
  folder as its last argument and no `ELECTRON_RUN_AS_NODE`).
- Real engine parity, Rust worker against the old Node helper, same JSONL sessions, models from the bundled catalog in
  scratch: streaming (moonshine-streaming-tiny) previews, revisions and final text identical; one-shot `transcribe` on
  the same model identical in 8 of 8 runs (auto and cpu). Whisper-tiny on this engine gives different text from run to
  run in both implementations, so it was not used for parity. The Rust worker exits 0; the Node helper exited by SIGKILL.

Packaging and wiring (cycle 1, second commit):

- `apps/speech-helper/` and `scripts/stage-speech-helper.sh` deleted; `koffi` and `transcribe-cpp` left the lockfile (and
  its `allowBuilds` rule). The five pinned `@transcribe-cpp/<platform>@0.4.1` library packages are optional dependencies
  of `apps/desktop` (pnpm installs only the running platform's), staged by `scripts/stage-speech-engine.sh` (contract and
  version check, no links, 60 MB budget, probe through `goat2-host --speech-worker` when a host binary is given).
- Desktop: `speechHelperEnv.ts` removed; the Dev app copies the engine to `Contents/Resources/bin/speech-engine`, signs
  its dylibs and probes it through the signed `goat2-host` (`scripts/build-dev-app.sh`).
- Release: `release-types.ts` drops speech-helper from `GOAT2_SERVER_HELPERS`; `server-archive-layout.ts` adds
  `speechEngineEntries` (`speech-engine/contract.json` + the platform library, none on Windows ARM64). The server
  archive, the Linux/Windows desktop packages (`resources/bin/speech-engine`), the macOS server archive (copied from the
  signed app), the binary-format verifier, both installers, `server_archive.rs` and `goat2-release.yml` (staging and the
  installed Windows app probe) follow it.
- Env: `GOAT2_SPEECH_HELPER_{ENTRY,NODE,RUN_AS_NODE}` removed from the scrub lists; `GOAT2_SPEECH_ENGINE_DIR` added.

Receipts for the second commit (macOS arm64):

- `pnpm install --frozen-lockfile` ok; `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0 (`release-types.ts` kept
  under 1,000 lines by moving the speech layout to `server-archive-layout.ts`).
- `node --test scripts/release/*.test.ts scripts/verify-electron-fuses.test.ts` with Node 26: 169 tests, 161 pass, 0 fail,
  8 skipped (Windows-only, no pwsh, no scratch binaries). The machine's default Node 22 cannot make ML-DSA keys, so one
  suite needs Node 26 (the repo pins 26.12.1).
- `apps/desktop` `node --test "src/**/*.test.ts"`: 1,450 tests, 1,444 pass, 0 fail.
- `bash scripts/test-install-goat2-server.sh` passes with `HOME` on a real path (with `~/.cache` a symlink to another
  volume one join assertion compares the two spellings and fails, independent of this change).
- `cargo test -p goat2-host-service`: 585 pass (the Linux-archive staging fixture also carries the macOS library name when
  the test runs on macOS); `cargo test -p goat2-engine-api -p goat2-parity` pass.
- `cargo clippy --all-targets -D warnings` clean for goat2-host-speech, goat2-host-service, goat2-engine-api, goat2-parity;
  goat2-host clean for `--lib --bins`. `--all-targets` on goat2-host stops on `tests/remote_computer_use.rs:228`
  (`OfflineOps` never constructed), a file with no change on this branch.

NOT RUN: a full `scripts/build-dev-app.sh` (heavy; its speech check was replaced and the stage script was run against the
debug host), the release workflow, Linux and Windows builds of the worker (`aarch64-apple-darwin` is the only installed
target; the Windows-only `libloading` calls were checked against the 0.9.1 source).

## Cycle 2: forge-helper staged Rust port plan (not started)

forge-helper cannot go in one lane: it is the whole GOAT 1 source-control layer (~54k lines without tests) behind about
50 methods, many of them credentialed writes with no-replay semantics. Plan, one provider family per lane, each behind a
host switch so the helper stays the fallback until the last family lands:

1. **Seam (small, first).** A router in `goat2-host-forge` sends a method to a native Rust driver when
   `GOAT2_FORGE_NATIVE=<family,...>` (later a setting) names its provider, else to `HelperBackend`. Contract tests replay
   the helper's recorded request/response pairs against both.
2. **GitHub reads** (most of the traffic): `pr.get/detail/list/search/timeline/activity/diff/diff_file_contents/
   checkout_info/viewed_files/check_log/workflow_runs/deployments/watch_fingerprints`, `issue.get/comments/search`,
   `repository.parent`, `forge.providers` for GitHub, `quota.spend` (the counting moves to Rust). reqwest with the
   existing credential admission, the ETag cache and GraphQL cost accounting.
3. **GitHub writes**: `pr.run_action/update/comment/update_comment/submit_review/reply_thread/set_*` and the issue writes,
   keeping `result_unknown` / `write_precondition`, no redirects on mutations, never a replay.
4. **GitLab** (reads, then writes; `glab` reads under the same git ceiling and process-group rules).
5. **Forgejo/Gitea**, **Bitbucket**, **Azure DevOps**, **GitCafe**, **Cursor Origin**.
6. **Removal**: delete `apps/forge-helper`, its stage script, its packaging, `forgeHelperEnv.ts` and `GOAT2_FORGE_HELPER_*`.

Each lane cites the v1 `file:line` of every behavior it ports, ports the helper's own tests to Rust first (RED), makes a
live read against a real repository per provider, and gets an independent review (credentials and writes are C4).

## Wave B note: where forge-helper starts Node

Until the port lands, the RunAsNode fuse can still go off if forge-helper runs on a real Node the app ships:

- Host: `crates/goat2-host-forge/src/forge/host/config.rs` `helper_config_from_vars` builds the command from
  `GOAT2_FORGE_HELPER_NODE` + `GOAT2_FORGE_HELPER_ENTRY`, or, without them, from `bundled_helper_entry(dir, "forge-helper")`
  and `bundled_node(dir)` (`<host dir>/node/bin/node`, Windows `node\node.exe`; `crates/goat2-engine-api/src/process.rs`).
  `run_as_node` comes only from `GOAT2_FORGE_HELPER_RUN_AS_NODE`, and `crates/goat2-host-forge/src/forge/helper/process.rs`
  `spawn` sets `ELECTRON_RUN_AS_NODE=1` only then (it clears the rest of the environment).
- Desktop: `apps/desktop/src/backend/forgeHelperEnv.ts` `applyForgeHelperEnv` (called from `apps/desktop/src/main.ts`)
  sets ENTRY to `Resources/forge-helper/dist/main.js`, NODE to the Electron binary and RUN_AS_NODE to 1.
- Cutover: ship the pinned Node at `Resources/node/bin/node` (signed, with the hardened-runtime entitlements Node needs)
  and set `GOAT2_FORGE_HELPER_NODE` to it without `GOAT2_FORGE_HELPER_RUN_AS_NODE` (no host change), or place `node/` and
  `forge-helper/` beside `Resources/bin/goat2-host` and drop the three variables so the headless discovery applies. The
  engine helper follows the same pattern in its own lane; this branch does not touch either launcher.

