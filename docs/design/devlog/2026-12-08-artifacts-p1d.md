# Artifacts P1-D: the web and desktop surface, and the store on by default

## Goal
A person can find, open, compare, restore and save durable artifacts from the GOAT window, on this machine and on
any machine of the mesh from the home window, and the store is on by default so the next Nightly has the feature.
Design: [artifacts-p1d.md](../artifacts-p1d.md).

## Baseline & Audit Evidence
- Baseline `3b6b614709` (goat2, 2026-12-08), P1-A/B/C landed (#4225 #4233 #4238 #4254 #4270, #4313 #4378 #4384 #4386).
- Observed (code read): the UI socket had only `subscribe_artifacts` and `artifact_render_open`; no list, read,
  version or write command, so a shell could not show or change anything. P1-D adds six closed client frames.
- Observed: `ui_thread_control` (`goat2-host-peer` `thread_commands.rs`) forwards whole client frames to the
  owning machine; the six frames reuse it with their own capability `ui_thread_control.artifacts/1`.
- Observed: the desktop shell CSP already sends `frame-ancestors 'none'` and `frame-src ... http:`
  (`ElectronProtocol.ts`, asserted in `ElectronProtocol.test.ts`), so the frame loads the host's render route
  as P1-C designed; no `goat-artifact://` scheme is needed.
- Observed: `destinationRail.logic.ts` is a verbatim v1 lift; GOAT 1 had no artifacts, so the `artifacts` id is
  resolved in the GOAT 2 seam `railPrefs.ts` (shown by default while `host_status.artifacts`) and the lift stays
  verbatim. `SidebarEnvironmentConnection` stays the null seam (GOAT 2 has one environment); the sidebar hydrates
  artifacts per machine from the feed instead (`useSidebarArtifactFeed`).
- Observed: the chat view logs one unrelated CSP report, "Framing '' violates ... frame-src", also on scene
  `v1-rich-blocks` with no artifact code involved; the e2e counts only reports that touch an artifact frame.
- GOAT 1 has no durable artifacts, artifact panel or frame bridge (P1-C devlog), so there is no v1 parity to keep
  beyond control order: one new rail item at the end, one new panel kind, one row per project group.

## Decisions
- Host API: `artifact_list`, `artifact_get`, `artifact_read_text`, `artifact_create`, `artifact_promote`,
  `artifact_restore`; writes keyed by `clientRequestId` in the store ledger (UI caller scope), restore is a new
  version with change `restore` guarded by `expectedVersion` (lane).
- Another machine: the frames and `subscribe_artifacts` carry `machine`; the connected host forwards them over
  Pen 2 and checks a forwarded text's SHA-256 against its version (`integrity_failed` otherwise); phones are
  refused until the Phase 2 mobile surface (lane).
- Save as artifact writes the live visual as a standalone document (the live-visual shell plus a final patch, chart
  runtime when used) with `artifact_create`; an html.render page is fetched and created the same way. Promote stays
  available to clients but the shell does not need it (lane).
- The frame: one render open per mount and version, `sandbox="allow-scripts allow-forms"`, hidden preload and a
  140 ms crossfade. Bridge (after review r1): the P1-C bootstrap now makes its own `MessageChannel` and sends the
  port with its hello; the shell takes only the iframe's first hello (its own window, origin `null`), ignores
  later ones and closes the port on the iframe's second load, so a document the artifact navigates to never reaches
  the bridge. A "hello before first load" gate was rejected: a `srcdoc` frame's load can reach the parent before
  its hello (lane).
- Switch: `GOAT2_ARTIFACTS_STORE` defaults on; `0`, `false` or `off` turn it off (lane, owner brief).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_artifacts_p1d` | ART-D | host API, forwarding, web + desktop surface, default on | 29f0530cdf, c47b23076c, eb3d1dc8f1, 3fa804f25a, 1c9a16ac74, f7d21ff030, then the switch (2026-12-08) |

## Verification Proofs
- Host (subagent, terra xhigh, reported and diff-checked): `cargo test -p goat2-host --test artifacts_ws` 5 passed;
  `--test remote_thread_view` 49 passed (forwarded list/read/restore/create, tampered text -> integrity_failed, peer
  without the capability refused before sending, remote subscription); `--test artifacts_store_switch` 6 passed
  (default on, `=0` off); goat2-contracts, -host-store, -host-peer, -host-skills 860 passed; goat2-host-ws --lib 265,
  goat2-host-mcp --lib 182; host integration suites touching artifacts or instructions 378 passed, 3 ignored; clippy
  `-D warnings` and `cargo fmt --check` clean.
- Desktop proxy (Linux, Electron from `apps/desktop`, xvfb, scratch probe): a `goat2://app` shell under the desktop
  CSP loads an http page whose CSP says `frame-ancestors goat2://app` and the page posts back; one saying
  `frame-ancestors goat2-nightly://app` is blocked (`ERR_BLOCKED_BY_RESPONSE`).
- Web: `apps/web/e2e/artifacts.spec.ts` 4 passed (rail -> list -> open -> version switch -> diff -> restore as v4 ->
  another machine's artifact -> markdown preview; save a live visual and open it; the frame refused inside
  `https://evil.example` (Chromium error page); thread sidebar "Artifacts (2)" -> right panel), zero CSP reports
  touching an artifact frame. Unit: `src/host/artifacts.test.ts` 5, `src/artifacts/lineDiff.test.ts` 4; browser:
  `src/artifacts/ArtifactFrame.browser.test.ts` 7 after review r1 (a navigated document's hello sent before its load
  gets nothing; a port-less first hello decides, red first: deciding only on a hello with a port fails it; the exact
  host bootstrap text read from `mod.rs` round-trips set/get through the shell). `cargo test -p goat2-host-assets
  --lib artifact_render` 17 passed. After the fixes: e2e 8/8 (`--repeat-each=2`); `goat2-host` artifacts_mcp 9,
  artifacts_render 3 (+1 ignored), artifacts_store_switch 6, artifacts_ws 5, remote_thread_view 49 (run by the lane).
- Unrelated failures seen on this lane and on the baseline `3b6b614709` alike (review worktree): web unit
  `remoteThreadOps.test.ts` (computer-use frames), e2e `shared-topbar` (2), `htmlrender` (1), `side-chat` (4).
- Gates: `pnpm -r typecheck` exit 0, `pnpm check:ratchets` exit 0, `scripts/check-layers.py --manifests` ok,
  `scripts/v1-lift.py --check` 0 problems, `node scripts/check-web-i18n.ts` 9 languages 0 missing.

NOT RUN: packaged desktop check on macOS (a `goat2://app` shell framing the http render route), the full Rust
workspace, Windows/macOS post-merge host runs.

Known failures not from this lane, observed failing at the baseline `3b6b614709` in the review worktree
(`cargo test -p goat2-host-core --lib` with both names: 2 failed): `control::tests::setting_descriptors_match_all_host_settings_fields_with_zero_drift`
and `mcp::extra_dispatch::tests::pull_request_watch_rate_limit_and_eight_failures`.

## Reviews
- Round 1 (Codex gpt-6.1-terra xhigh, task thr_f88f7cd2233f267cb5e4a00b612a7267) on `3fa804f25a` + the uncommitted
  switch: REQUEST_CHANGES. P1: the shell posted the port into the frame with `"*"` after a hello; an artifact that
  navigates itself could have its new document say hello before that document's load (or receive a queued port) and
  use this artifact's storage. P2: save keys named only the thread and a 32-bit hash of the text; the render test
  relied on an inherited switch. All fixed in `1c9a16ac74` (bootstrap-owned port, first hello only, keys over the whole
  request with SHA-256, explicit switch in the test).
- Round 2 (same reviewer, continueFrom) on `1c9a16ac74`: APPROVE. P2 fix-forward (no stable retry key without
  `crypto.subtle`) fixed in `f7d21ff030`.
