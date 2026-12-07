# Artifacts P1-C: render route, owner serving over Pen 2, storage bridge, blob GC

## Goal
A durable HTML artifact renders in a frame that only its own GOAT shell may embed, can keep data with
`window.goat.storage` through a host-minted bridge handle, renders from another machine only after its
bytes matched their SHA-256 over Pen 2, and its unreferenced blobs leave disk an hour after their last
version, never sooner and never while pinned or held; all behind `GOAT2_ARTIFACTS_STORE` until P1-D wires
a surface. Design: [artifacts-p1c.md](../artifacts-p1c.md).

## Baseline & Audit Evidence
- Baseline `e91b898467` (P1-B stack tip, branch `goat2_artifacts_p1b_ws`, PR #4270 stacked on #4254,
  #4238, #4233, #4225; all open on 2026-12-07).
- Observed (code read): `goat2-host-assets` `HTML_CSP` is the Visualize sandbox policy without
  `frame-ancestors`; `/api/assets/` answers `Access-Control-Allow-Origin: *` (`with_cors`), so the render
  route is a separate router with no CORS.
- Observed: `ui_assets/1` reads compare ETags between chunks, not content hashes
  (`assets/remote.rs` at `e91b898467`); P1-C adds `ui_assets.artifacts/1` with whole-text SHA-256.
- Observed: P1-A GC unlinks a blob as soon as `ref_count` reaches 0 (`artifacts/mod.rs` `gc`), trusting the
  counter; P1-C adds a durable grace stamp and a version-row check.
- Observed: hosted `apps/web/public/_headers` already sends `frame-ancestors 'none'`; the desktop shell CSP
  had none. Headless Chrome (2026-12-07): a page with `frame-ancestors 'none'` still loads its own `srcdoc`
  and `blob:` iframes and blocks only same-origin pages carrying that policy; the desktop frames only
  `/live-visual-shell.html`, which keeps its own `'self'` policy.
- GOAT 1 has no durable artifacts, artifact KV or frame bridge, so these are new.

## Decisions
- Slices: C1 GC, C2 render + storage, C3 owner serving; one branch, reviewed together (lane).
- The frame's `frame-ancestors` comes from a closed shell list per runtime; mobile gets `'none'` (its
  WebView loads the frame top-level) and no bridge (lane).
- A bridge handle is minted whenever the shell asks for a bridge and names the granted subset (possibly
  empty), so an undeclared capability is refused with 403 `capability_not_granted` (lane).
- Handles live in memory, bound to the UI connection's liveness flag; a newer open of the same artifact
  on the same connection makes older handles stale (lane).
- `artifact_render_open` is never deduplicated (each open is a new frame generation) and is local-UI only
  until P1-D (phone policy), as `subscribe_artifacts` (lane).
- Owner serving reads under `ControlThreads` peer access, as `ui_assets/1`; remote renders get no storage
  (the KV lives with the owner) (lane).
- "No cloud fallback": the only path is the Pen 2 peer stream (Noise IK end to end; a relay carries
  ciphertext); nothing is cached or fetched elsewhere on failure (lane, from the PRD wording).
- Only `storage` may be declared in P1-C; `ai`, `offlineSnapshot`, `share` are refused (lane).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_artifacts_p1c` | ART-C | C1 + C2 + C3 (stacked on #4270) | local (2026-12-07) |

## Verification Proofs
- C1 red-first: with the P1-A GC predicate restored, 5 of 7 `artifacts::gc_tests` fail; with the change
  `cargo test -p goat2-host-store --lib artifacts` -> 55 passed (before KV), then KV worker: 11 passed.
- C2: `cargo test -p goat2-host-assets --lib artifact_render` -> 11 passed (+4 remote fetch tests).
- C2/C3 host: `cargo test -p goat2-host --test artifacts_render` -> 3 passed; `-- --ignored` (headless
  Chrome): embedded from `http://localhost:5733`, blocked from `http://evil.example:5733` and from a page of
  a GOAT origin the frame was not opened for.
- C3 host: `cargo test -p goat2-host --test remote_thread_view` -> 47 passed, 1 failed (a worker refusal
  classified by reason, fixed to classify by `permission_denied` code).

NOT RUN: macOS and Windows runs (post-merge tasks), 50-run load proof (no new crash path; GC grace is a
predicate change inside the existing two-step GC).

## Reviews
(pending: local terra xhigh review before the PR)
