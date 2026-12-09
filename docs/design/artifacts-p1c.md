# GOAT Artifacts P1-C: render route, owner serving over Pen 2, storage bridge, blob GC

Status: design for lane ART-C (branch `goat2_artifacts_p1c` and its slices). Source: the Artifacts PRD
(`prd-src/artifacts/000_prd.md`, section "P1-C"). Builds on [P1-A](./artifacts-p1a.md) (store) and
[P1-B](./artifacts-p1b.md) (tools, socket). Everything here stays behind the P1-A switch
`GOAT2_ARTIFACTS_STORE` until P1-D wires a surface (PART1 rule 6): with the switch off the routes answer
404, the socket command answers `not_available` and no peer op is served.

## 1. What already existed and is reused

| Need | Reused from | What P1-C adds |
|---|---|---|
| Opaque-origin frame CSP | `goat2-host-assets` `HTML_CSP` (Part 12 Visualize: no `allow-same-origin`, no network egress) | the same policy plus `frame-ancestors <exact shell origin>` and the frame response headers (section 3) on a route of its own |
| Capability-token URLs, guard exception for iframe GETs | `/api/assets/{token}/{name}` claims (`assets/mod.rs`), `http_guard::is_asset_read_request` | a separate claim table and route prefix, so `/api/assets/` CORS (`*`) stays untouched and the render route sends no CORS header |
| Host-to-host reads | `ui_assets/1`: `open_and_handshake_peer_rpc` (hello device check), peer access (`ControlThreads`), `LoopbackDialer` test mesh | peer ops for artifact text, Noise-key pinning per render, SHA-256 verification of the whole text against the version's `contentSha256` (the asset path only compares ETags) |
| Blob lifetime | P1-A two-step GC (`deleting` rows), `pending_blob_writes` intents, startup recovery (orphans, ref_count repair) | a durable 1-hour grace (`blobs.unreferenced_at_ms`, schema 3) and a reference check against version rows before a row is marked |

Nothing in GOAT 1 or GOAT 2 had an artifact KV or a frame bridge capability, so those are new.

## 2. Slices

| Slice | What | Crates |
|---|---|---|
| C1 GC | schema 3, grace, retention-safe marking, periodic sweep | goat2-contracts, goat2-host-store, goat2-host-core |
| C2 render + storage | render claims, `/api/artifacts/render/...`, frame headers, `artifact_render_open`, bridge handles, KV, `/api/artifacts/storage` | goat2-contracts, goat2-host-store, goat2-host-assets, goat2-host-kit, goat2-host-core, goat2-host-ws, goat2-host |
| C3 owner serving | peer ops over Pen 2, pinning, SHA-256, fail closed | goat2-host-peer, goat2-host-core, goat2-host-assets |

## 3. Render route

`artifact_render_open {artifactId, version?, shell, capabilities?, machine?}` (UI socket, owner sessions
only) answers `artifactRender {renderUrl, expiresAt, artifactId, version, versionId, contentSha256,
frameGeneration, bridgeHandle?}`. The host mints a render token (32 random bytes, hex) naming an
in-memory claim `(artifactId, versionId, shellOrigin, frameGeneration, bytes source)`; it lives 1 hour
and a host restart ends it (as asset claims). `renderUrl` is
`/api/artifacts/render/{renderToken}/{slug}` with `slug` = `index.html`.

`shell` names the runtime the frame's parent runs in, and the host derives `frame-ancestors` from it:

| `shell.kind` | `shell.origin` | `frame-ancestors` |
|---|---|---|
| `desktop` | one of `goat2://app`, `goat2-dev://app`, `goat2-nightly://app` | that origin |
| `web` | `https://app.trygoat.ai`, `https://nightly.app.trygoat.ai`; the Vite dev origins only when the host allows dev origins | that origin |
| `mobile` | none (the WebView loads the URL top-level) | `'none'` |

Any other origin is `invalid_request`. GET `/api/artifacts/render/{token}/{slug}` (GET/HEAD only) serves
the version's text when the claim exists, the slug matches and the version still exists (a local
version pruned since answers 404). Only `html` artifacts render here (other kinds are drawn by the
shell itself): anything else is 415. Response headers:

- `Content-Security-Policy: <HTML_CSP>; frame-ancestors <ancestor>`
- `Permissions-Policy`: every powerful feature denied (`camera=(), microphone=(), geolocation=(), ...`)
- `Referrer-Policy: no-referrer`, `X-Robots-Tag: noindex, nofollow, noarchive`
- `X-Content-Type-Options: nosniff`, `Cache-Control: no-store`, `Content-Type: text/html; charset=utf-8`
- no `Access-Control-Allow-Origin` (the frame is a navigation, never a CORS read)

Refusals carry the same no-store/nosniff headers and no body detail. The guard lets GET/HEAD on
`/api/artifacts/render/` through without an Origin (iframe navigation), with the asset path's traversal
and encoded-separator checks; the token is the capability.

Top-level shells keep `frame-ancestors 'none'`: hosted `apps/web/public/_headers` already sends it and
the desktop shell CSP (`makeDesktopContentSecurityPolicy`) gains it; the live-visual shell keeps `'self'`.

## 4. Storage bridge

An artifact declares the storage capability (`ArtifactCapabilities.storage`, set by `artifact.create`
`capabilities: {storage: true}`). `artifact_render_open` with `capabilities: {storage: true}` on such an
artifact also mints a bridge handle: 32 random bytes bound to
`(ownerSessionId, artifactId, versionId, capabilitySet, frameGeneration)`. `ownerSessionId` is the
UI connection that asked; its handles end when it disconnects. `frameGeneration` counts render opens per
`(ownerSessionId, artifactId)`; a new open makes every older handle of that pair stale. The handle is
given to the shell only: the frame never sees it. The rendered document gets a small bootstrap that
defines `window.goat.storage.{get,set,delete,keys}` and talks to its parent over `postMessage` aimed at
the exact shell origin; the shell (P1-D) forwards each call to the host with the handle.

`POST /api/artifacts/storage/{op}` (`op` = `get | set | delete | keys`), `Authorization: Bearer <handle>`,
JSON body `{frameGeneration, key?, value?}`:

| Check | Status |
|---|---|
| no, unknown, expired or guest credential (anything not an owner-minted handle) | 403 `forbidden` |
| `frameGeneration` not the handle's, or no longer the current one | 403 `stale_frame` |
| handle without `storage` (artifact did not declare it, or the shell did not ask) | 403 `capability_not_granted` |
| key not 1..=512 bytes of UTF-8 without control characters; bad body | 400 `invalid_request` |
| value over 256 KiB (UTF-8 bytes) | 400 `value_too_large` |
| more than 1,000 keys or 10 MiB (keys + values) for the artifact | 400 `quota_exceeded` |
| more than 30 writes (set, delete) per minute for the artifact | 429 `rate_limited` |
| `set` while the data volume has less than the store's free-space floor (512 MiB, P1-A section 6) or its free space cannot be read; `get`, `keys` and `delete` still answer | 507 `disk_space_low` |

CORS on this route answers only allowed shell origins (exact echo, `Vary: Origin`), never `*`.

KV storage: `<dataDir>/artifacts/kv/<artifactId>.sqlite` (0o600, WAL, hardened opener of P1-A), one
table `kv(key TEXT PRIMARY KEY, value TEXT, updated_at_ms)`. Totals are computed inside the write
transaction. Deleting an artifact deletes its KV file; recovery deletes KV files of artifacts that are
gone. Remote (C3) renders get no storage capability in P1-C.

## 5. Owner serving over Pen 2 (C3)

`artifact_render_open` with `machine` asks the owner over the peer link: the host resolves the owner as
a current, bound mesh member (a revoked or unknown node is refused before any dial), opens the Pen 2
stream (Noise IK, end-to-end encrypted to the owner's pinned static key; a relay sees only ciphertext),
checks the hello's device id equals the asked node id, and reads the text in chunks
(`ArtifactRenderRead`, at most 1 MiB in total, the inline cap). Every chunk names the same
`versionId` and `contentSha256`; after the last one the host hashes the whole text and serves it only if
it equals `contentSha256`. Any failure (dial, identity, a changed version mid-read, a hash mismatch, an
oversize answer) fails the open closed (`integrity_failed` / `not_available`): no cached copy, no
cleartext or cloud path, no partial render. The owner answers only peers allowed `ControlThreads` and
only with its store open.

## 6. Blob GC (C1)

Schema 3 adds `blobs.unreferenced_at_ms` (NULL while some version names the blob). Every statement that
lowers `ref_count` to 0 (pruning, delete) stamps it; every revival (dedup, a writer reviving a
`deleting` row) clears it; recovery's ref_count repair sets it for rows it found at 0 and clears it for
the rest. GC marks a row `deleting` only when `ref_count = 0`, no version row names the hash (checked
again, not trusted from the counter), no intent names it, and `unreferenced_at_ms + 1 h <= now`. Pinned
versions are never pruned and held versions (share, offline snapshot: `hold_count > 0`) block delete,
so their blobs always have a version row and survive any GC and restart. A blob inside its grace stays
a dedup target and counts toward the quota. The host runs `maintain()` (GC + WAL) every 10 minutes.

## 7. Tests (acceptance map)

| Acceptance | Test |
|---|---|
| GC frees unreferenced blobs after the grace, keeps them inside it, keeps pinned and held ones across restart | `goat2-host-store` `artifacts/gc_tests.rs` |
| KV limits: 256 KiB, 1,000 keys, 10 MiB, 30 writes/min | `goat2-host-store` `artifacts/kv` tests |
| frame headers, `frame-ancestors` per shell, no ACAO, `/api/assets/` CORS unchanged | `goat2-host-assets` and `crates/goat2-host/tests/artifacts_render.rs` |
| embedding from `https://evil.example` blocked, the shell origin allowed | headless Chrome check (section 8 of the devlog) |
| guest token, stale `frameGeneration`, undeclared capability, > 256 KiB -> 403/400 | `crates/goat2-host/tests/artifacts_render.rs` |
| tunnel failure fails closed, tampered chunk fails SHA-256, wrong / revoked node rejected | host tests over the loopback mesh and a tampering chunk source |
