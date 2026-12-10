# Surface parity burndown (shared-core forks, unwired operations, phone gaps)

## Goal

Lower the two surface-parity ratchets in `scripts/surface-parity.json` (devlog
[2026-12-11-surface-parity-gates](./2026-12-11-surface-parity-gates.md)) with real changes: remove shared-core forks,
wire operations a surface needs, and classify the rest with evidence from host code. Out of scope for this lane:
`packages/v1/`, `crates/goat2-host-core/src/`, the web composer, `timeline/assetUrl.ts`, the web browser seam, the
sidebar, `ThreadMarkdownImage.tsx` and `scripts/ratchets.json`.

## Baseline & Audit Evidence

Base `origin/goat2` b61dac981dc (2026-12-11, after #5103): 12 baseline forks, `trackedBaselineMax` 88 (11 operations
x desktop/web/hosted = 33 slots, 55 mobile slots).

- Observed: `phone_frame_policy` in `crates/goat2-host-ws/src/ws/phone.rs` maps every `ClientFrame` to a phone scope or
  `LocalUiOnly` with no wildcard arm. A scripted read of that function shows 39 of the 55 mobile gaps are `LocalUiOnly`
  (machine join, trust and SSH, identity, keybindings, storage measurement and cleanup preview, memory maintenance,
  artifact content writes, project clones, `locate_thread`, `approve_worktree_script`, scheduled task create/delete).
  The other 16 take `orchestration:read`, `orchestration:operate` or `settings:write`.
- Observed: the phone sends GOAT 2 frames only through the method table of
  `packages/v1/client-runtime/src/goat2/session.ts`; `apps/mobile/src` has no frame sender of its own and no
  `HostClient`. Every remaining phone gap needs a new session method in `packages/v1/`.
- Observed: the cards subscription answer replays every bot's `bot_work_changed` rows
  (`crates/goat2-host-ws/src/ws/cards_answer.rs`), and `BotInspector` reads them from the host store.
- Observed: bot notes live in `bots/<botId>/MEMORY.md` under the memory folder
  (`crates/goat2-host-memory/src/memory/bot_notes.rs`); Settings > Memory lists them in its Bots group
  (`memoryViewModel.ts`) and edits them with the memory frames.
- Observed: `HostClient.measureStorage` existed with tests, but no screen called it; Settings > Storage said
  "not available on this host yet" for GOAT folders.
- Observed: the web artifact viewer had no pin control; the phone had one, with its own copy of the 25-pin cap.
- Observed: the gate's shared reach is name based. A local binding inside a function (`const targets` in
  `createForgeCommands`, `const blocked` in `HostClient.command`) let a surface that reads `.targets` or `.blocked`
  reach the shared command tables. Common names (`command`, `gitStatus`) still reach most of `HostClient`, so the
  phone is credited with `watch_thread_pull_request` although its watch is a GOAT 1 RPC.

## Decisions

- Forks: the web link-target seam and the phone file-path helpers import `isAbsolutePath` / `isWindowsAbsolutePath`
  from `@goat2/client/path`; desktop Downloads calls `Buffer.byteLength` directly; the web device stream's per-code-point
  helper is `codePointUtf8ByteLength`. `media-path-rules` now pairs the host with `@goat2/client` only. The phone copy
  required a separator after a drive letter; the shared rule also treats a bare `C:` as absolute (unchanged on web).
- New shared module `packages/goat2-client/src/artifactPins.ts` (shared-core entry `artifact-pin-rule`): the 25-pin cap,
  which pin control a version offers, and the refusal code. The phone's `artifactsModel.ts` re-exports it.
- Web: Settings > Storage > Disk usage shows GOAT folders from `measure_storage` when `host_status.storageMeasure` is
  true (an explicit Measure button, largest category first, partial and unsupported states, an error with a retry);
  older hosts keep the previous section. The hosted web offers no measurement: its Pen session is refused
  `measure_storage` (`LocalUiOnly`), so hosted is classified `na` with that evidence (review round 2, P1). The artifact viewer pins and unpins the shown version and marks pinned
  versions in the picker. The thread PR popover offers Watch for changes / Stop watching beside Unlink through
  `@goat2/client` `setThreadPullRequestWatch`, gated for other machines like link and unlink.
- Classified `na` with the evidence above: 39 phone gaps (`LocalUiOnly`), the fleet summary trio on desktop/web/hosted
  (the web reads the whole fleet from `subscribe_fleet`), `list_bot_work` and the bot notes reads on desktop/web/hosted.
- Gate: a function's local binding is no longer an entry into the shared core (`SharedReach.entries`); the call graph
  is unchanged. The phone's `watch_thread_pull_request` stays `tracked:baseline` by hand: the gate prints a note that it
  has an implementation, which is the remaining name-based leniency, not a real path.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_surface_parity_burndown` | surface parity burndown lane | forks, web wiring, classification, gate fix | pushed head, see the PR (2026-12-11) |

## Verification Proofs

Observed on 2026-12-11 on this branch merged with `origin/goat2` bba00f340e6 (Node 26.12.1):

- `node scripts/check-surface-parity.ts` -> 0 findings (361 operations x 4 surfaces, 22 tracked:baseline gaps, 6
  baseline forks, 5 paired domains, 16 vector files); one note, the phone's `watch_thread_pull_request` false credit
  described above. `node --test scripts/check-surface-parity.test.ts` -> 25 passed (the local-binding test fails
  without the `entries` change).
- RED first: dropping the six fork baseline entries gave 6 findings before the code changes; the path identity tests
  (web, phone), `artifactPins.test.ts`, `forgeCommands.test.ts` (watch routing), `ArtifactViewer.pins.test.tsx`,
  `storageMeasurement.test.tsx` (module missing; later the double click) and the PR chip watch test (later the checks
  reload) each failed before their change.
- `pnpm --filter @goat2/client test` 1227 passed; phone `src/features/files` + `src/features/artifacts` 74 passed;
  desktop `Downloads.test.ts` 10 passed; web forge seam 298 passed, storage + artifacts + path tests passed.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n` (9 languages, 0 problems),
  `python3 scripts/v1-lift.py --check` (0 problems), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- Web screenshots (Playwright against the demo host, scenes `storage-measure` and `pr-watch`, `artifacts`), light and
  dark: GOAT folders measured, artifact pinned, PR watch on.
- Review: three rounds with GPT-6.1 Terra at high effort. Round 1: no P0/P1 (P2: bare `C:` on the phone, below).
  Round 2: one P1 (hosted `measure_storage` dropped without a hosted path), fixed with a test; P2 double click fixed.
  Round 3: PASS, no P0/P1; its P2 (a slower checks read overwriting a newer live update) is fixed.

NOT RUN: the iOS Simulator / Android emulator check and screenshot for the two `apps/mobile/src` changes (this Mac has
no Xcode and no Android SDK; `xcrun simctl` is missing). Pre-existing failures on the base, unrelated:
`apps/web/src/artifacts/artifactShell.test.ts` (`_headers` policy) and `visualizeSecurity.test.ts` (folded turn copy).
Full CI (`scripts/ci-full.sh`) not dispatched.

## Open Gaps

- 16 phone gaps the host allows (`get_thread_workspace_status`, `list_worktrees`, delete receipts, `work_stall_*`,
  bot proposals and work, `watch_thread_pull_request`, `pool_primary_set`, dev import, `artifact_render_open`,
  `get_machine_new_thread_options`) need session methods in `packages/v1/client-runtime/src/goat2/` (owned by Cut 2B).
- Bot proposals (`list_bot_proposals`, `resolve_bot_proposal`) have no UI on any surface; the host drops
  `BotProposalChanged` before the wire, so a proposals view would read on open and after each answer.
- The phone treats a bare `C:` as absolute now (the shared rule; the host's media rule wants a separator after the
  drive letter). A one-off degenerate link target; aligning `@goat2/client` with the host is a media-path-rules change.
- Six forks remain: the paste threshold and `utf8ByteLength` in `largePaste.ts` (composer lane), the two
  `resolveAssetUrl` copies (doc viewer lane and `packages/v1`), the paste threshold and per-code-point helper in
  `packages/v1/client-runtime`.
- The gate's name-based shared reach still over-credits surfaces through common member names (`command`,
  `gitStatus`); making it exact needs import-level reach per surface.
