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
| `goat2_artifacts_p1c` | ART-C | C1 + C2 + C3; review APPROVE `4a1abd1392` | landed #4313 `9670363a95` (2026-12-07) |

## Verification Proofs
- C1 red-first: with the P1-A GC predicate restored, 5 of 7 `artifacts::gc_tests` fail; with the change
  `cargo test -p goat2-host-store --lib artifacts` -> 55 passed (before KV), then KV worker: 11 passed.
- C2: `cargo test -p goat2-host-assets --lib artifact_render` -> 11 passed (+4 remote fetch tests).
- C2/C3 host: `cargo test -p goat2-host --test artifacts_render` -> 3 passed; `-- --ignored` (headless
  Chrome): embedded from `http://localhost:5733`, blocked from `http://evil.example:5733` and from a page of
  a GOAT origin the frame was not opened for.
- C3 host: `cargo test -p goat2-host --test remote_thread_view` -> 48 passed (a worker member's stream is
  closed by the owner's peer router before dispatch, so A reports `not_available`; fail closed).
- `cargo test -p goat2-host-mcp --lib` -> 180 passed; `goat2-host-peer`, `goat2-host-skills`,
  `goat2-contracts` (with `GOAT2_CONTRACTS_BLESS=1 --test generated`) green; clippy `-D warnings` clean on
  every touched crate; `cargo fmt --check` clean; `pnpm -r typecheck` exit 0 (the demo host answers
  `artifact_render_open` with `not_available`); `pnpm check:ratchets` pass; desktop
  `ElectronProtocol.test.ts` 2 passed.
- Pre-existing on base, not touched: goat2-host-ws `phone_frame_policy_enforces_required_scopes_for_narrowed_pairings`
  (its `pull_request_check_log` sample lacks the required `checkUrl`).
- Round 1 fixes: store `with_kv` under a KV gate that `delete` holds exclusively; `list_delete_tests`
  `a_delete_waits_for_an_in_flight_storage_write_and_leaves_no_file` and render
  `a_handle_of_a_pruned_version_is_stale`; store 67 passed, render 17 passed, host render 3 passed.

NOT RUN: macOS and Windows runs (post-merge tasks), 50-run load proof (no new crash path; GC grace is a
predicate change inside the existing two-step GC).

## Reviews
- Round 1 (terra xhigh, task thr_1a42e310cb69df0210edbd5feb4f836f) on `e162a46c3b`: REQUEST_CHANGES. P1: a
  storage `set` racing an artifact delete could recreate the deleted artifact's KV file. P2: a handle of a
  pruned version kept storage access. P2: generation and liveness were checked before the write, so an
  in-flight write of a replaced frame could land. All three fixed: every call runs through
  `ArtifactStore::with_kv`, which, under a KV gate the delete holds exclusively, rechecks the artifact,
  its declared storage, the frame's version and the handle (alive, current generation) right before the
  operation.

- Round 2 (same reviewer, continueFrom) on `4a1abd1392`: APPROVE. The delete/recreate race is closed; no
  lock-order deadlock. P2 fix-forward: (a) a `set` that passed `still_valid` can still commit after a newer
  open or a disconnect while it waits for the KV mutex; (b) update/prune does not take the KV gate, so an
  in-flight operation of a frame whose version is being pruned can finish; (c)
  `a_delete_waits_for_an_in_flight_storage_write_and_leaves_no_file` proves the delete waited with a fixed
  sleep, not that it was attempted.

- Fix-forward `827af50f73` (branch `goat2_artifacts_p1c_ff`): writes ask the handle again under the KV writer
  lock (`set_guarded` / `delete_guarded`); transaction B of an update takes the KV gate (KV gate, then writer,
  as delete); the delete race test proves the delete asked for the gate. Store 69 passed, render 17, host
  render 3, clippy and fmt clean. Light check (terra xhigh, task thr_dbe53dd49b65e1e12ed6fbb606918768):
  APPROVE. Accepted by design: the guard is the write's linearization point; a newer open or disconnect
  that lands after it does not undo the write (holding the render state lock across the KV commit would
  invert the lock order). Noted: the two race tests are negative checks that cannot fail with a working
  gate but could pass vacuously if the deleting or updating thread is not yet scheduled.

## Post-merge (2026-12-07)

- #4313 landed as squash `9670363a95` (merged with `--match-head-commit 63689e591d` after fast CI green).
- goat2 compile break: #4369 and #4313 each added a mesh capability and bumped the fixed
  `MESH_CAPABILITIES` length on their own; both squashes together had one entry too many. Fixed for good
  by #4376 `d2b4ac46cf` (the list is a slice now; another lane).
- macOS (Mac mini, coordinator task thr_152664e8c3c946b7b4a29602b13e1738, at `9670363a95`): 9 KV unit tests
  failed with a value-free SQLite error under the default macOS TMPDIR (below `/var -> /private/var`); all
  67 passed with TMPDIR=/private/tmp. `ArtifactKv` opened its files with SQLite no-follow without resolving
  its folder's ancestors (production paths were canonical through `ArtifactStore::open`). Fixed by #4378
  `4424d4bb13`: red first on Linux with `a_kv_folder_below_a_symlinked_ancestor_works`, store 68 passed.
- Windows (DESKTOP-7ITA50E, task thr_6369bb2791034d9e833ec6596af25d96, at `9670363a95`): store artifacts 62
  passed, assets artifact_render 17 passed; host targets did not compile (the break above). Rerun at
  `4424d4bb13`: task thr_93562d848775492e86c38bd4c95e0bb3.
- Fix-forward #4384 landed as `9f10b24701` (guarded KV writes, update prune under the KV gate, race test proves
  the queued delete).
- Windows rerun at `4424d4bb13` (task thr_93562d848775492e86c38bd4c95e0bb3): store artifacts 62, assets
  artifact_render 17, goat2-host artifacts_render 3 (+1 ignored) / artifacts_store_switch 4 / artifacts_mcp 9 /
  artifacts_ws 2, remote_thread_view artifact owner-serving tests pass. Its one failure,
  `workspace_controls_apply_and_replay_on_the_owner` ("managed worktree identity is unsupported on this
  platform"), is a Windows worktree handoff issue outside ART-C, routed by the coordinator.
- macOS rerun at `4424d4bb13` (Mac mini, coordinator task): store artifacts 68, assets 17, artifacts_mcp 9,
  artifacts_render 3, artifacts_store_switch 4, artifacts_ws 2, remote_thread_view 15. The opt-in Chrome test
  timed out (it waited for `--dump-dom` output that macOS Chrome never ended, also at the parent commit).
  Fixed by #4386 `8ce61a5e47`: the page reports its verdict to the test server, the test waits for Chrome's
  page request (proof it started) and then the verdict, and kills Chrome; mock keychain and no crash
  reporter. Mac mini proof: 3/3 passed (about 7 s each), no Chrome left behind. Linux: 3/3 passed.
- ART-C done: P1-C on goat2 at `9670363a95`, `4424d4bb13`, `9f10b24701`, `8ce61a5e47`.
