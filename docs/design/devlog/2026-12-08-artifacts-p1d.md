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
- The frame: one render open per mount and version, `sandbox="allow-scripts allow-forms"`, a port only for the
  iframe's own window after its hello, the port closed on the iframe's second load (a document the artifact navigated
  to never gets the bridge), hidden preload and a 140 ms crossfade (lane).
- Switch: `GOAT2_ARTIFACTS_STORE` defaults on; `0`, `false` or `off` turn it off (lane, owner brief).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_artifacts_p1d` | ART-D | host API, forwarding, web + desktop surface, default on | in progress (2026-12-08) |

## Verification Proofs
- Host (subagent, terra xhigh, reported and diff-checked): `cargo test -p goat2-host --test artifacts_ws` 5 passed;
  `--test remote_thread_view` 49 passed (forwarded list/read/restore/create, tampered text -> integrity_failed, peer
  without the capability refused before sending, remote subscription); `--test artifacts_store_switch` 6 passed
  (default on, `=0` off); goat2-contracts, -host-store, -host-peer, -host-skills 860 passed; goat2-host-ws --lib 265,
  goat2-host-mcp --lib 182; host integration suites touching artifacts or instructions 378 passed, 3 ignored; clippy
  `-D warnings` and `cargo fmt --check` clean.
- Web: `apps/web/e2e/artifacts.spec.ts` 4 passed (rail -> list -> open -> version switch -> diff -> restore as v4 ->
  another machine's artifact -> markdown preview; save a live visual and open it; the frame refused inside
  `https://evil.example` (Chromium error page); thread sidebar "Artifacts (2)" -> right panel), zero CSP reports
  touching an artifact frame. Unit: `src/host/artifacts.test.ts` 5, `src/artifacts/lineDiff.test.ts` 4; browser:
  `src/artifacts/ArtifactFrame.browser.test.ts` 5 (red first: with the second-load revocation disabled, the
  navigated-document test fails).
- Gates: `pnpm -r typecheck` exit 0, `pnpm check:ratchets` exit 0, `scripts/check-layers.py --manifests` ok,
  `scripts/v1-lift.py --check` 0 problems, `node scripts/check-web-i18n.ts` 9 languages 0 missing.

NOT RUN: packaged desktop check on macOS (a `goat2://app` shell framing the http render route), the full Rust
workspace, Windows/macOS post-merge host runs.

Known failures not from this lane (subagent evidence: they fail with the store off and no touched source differs from
the baseline): `goat2-host-core` `control::tests::setting_descriptors_match_all_host_settings_fields_with_zero_drift`
and `mcp::extra_dispatch::tests::pull_request_watch_rate_limit_and_eight_failures`.

## Reviews
- Pending: one local Codex gpt-6.1-terra xhigh review (iframe, CSP, bridge, forwarding).
