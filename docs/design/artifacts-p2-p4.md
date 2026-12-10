# GOAT Artifacts P2-P4 cores and mobile Artifacts

Status: cores built and tested (2026-12-10, lane Artifacts-P2-4); no product path calls P2, P3 or P4 yet. The
mobile Library's Artifacts segment and the `artifact_set_pinned` command are wired end to end. Devlog:
[2026-12-10-artifacts-p2-p4-mobile.md](./devlog/2026-12-10-artifacts-p2-p4-mobile.md).

## 1. What exists

| Part | Where | Reached from |
|---|---|---|
| P2 published snapshots (redaction review, immutable copies, fail-closed revocation, publish switch) | `crates/goat2-host-assets/src/artifact_snapshot/published.rs`, `revocation.rs`, `keys.rs` | tests only |
| P3 `IsolatedTextCompletion` | `crates/goat2-host-assets/src/artifact_ai.rs`; driver proof `EngineFactory::text_completion_isolation` (`goat2-engine-api`), Claude implementation `goat2-engine-claude` `text_generation.rs` | tests only |
| P4 owner-device offline snapshots | `crates/goat2-host-assets/src/artifact_snapshot/offline.rs`, `keys.rs` | tests only |
| Records and refusal codes | `crates/goat2-contracts/src/artifact.rs` (`PublishedSnapshotRecord`, `OfflineSnapshotHeader`, `ArtifactSnapshotErrorCode`, `ArtifactSnapshotTransport`); not on the UI socket, not codegen roots | the cores |
| Pin a version | `artifact_set_pinned` client frame, host-core handler, phone policy `orchestration:operate` | desktop socket, phone over Pen |
| Mobile Artifacts | `apps/mobile/src/features/artifacts/`, Library tab third segment | the phone app |

## 2. P2: published snapshots

1. `scan(text)` runs the shared secret ruleset (`goat2-secret-redaction`) line by line, plus a home-folder path rule
   (`/Users/<name>`, `/home/<name>`, `C:\Users\<name>`, JSON-escaped too). It reports findings by line and builds the text
   a publish would upload; it never rewrites silently. `review_sha256` hashes (source hash, findings, published hash).
2. `PublishedSnapshotStore::create` refuses, writing nothing, unless the text matches the version's
   `contentSha256`, the artifact does not declare `ai`, the lifetime is 1 ms to 90 days and an `OwnerReview` carries
   this exact `review_sha256`. It writes `content.txt` (the redacted text, its own `publishedContentSha256`),
   `manifest.json` and an HMAC of the manifest into a staging folder and renames it to `snapshots/pub_<128-bit id>/`.
   A second publish of the same version is a new snapshot; nothing is ever rewritten.
3. `serve` checks, in order: the revocation list (fail closed), the manifest HMAC, expiry, the content hash.
4. `revoke` writes the revocation first, then deletes the copy, so a copy that fails to delete is still never served.
5. The record's `transport` is always `tls_not_e2ee`; `ARTIFACT_PUBLISH_TRANSPORT_LABEL` is the person-facing words.
6. `PublishGate`: off by default. `GOAT2_ARTIFACTS_PUBLISH_ENDPOINT` may name an `https` URL without credentials;
   without one `target()` answers `publish_not_configured`. The cores contain no network client, so nothing leaves the
   machine whatever the setting.

The revocation list (`published-revocations.json`) is created only together with a new store (before its
`snapshots/` folder exists). Every list read or change holds an OS file lock on `<list>.lock`. After that a missing,
unreadable or malformed list refuses every serve (`revocation_unavailable`), and a revoke against such a list changes
nothing.

## 3. P3: isolated text completion

`IsolatedTextCompletion::complete` runs only when all hold: the artifact declares `capabilities.ai`; the viewer has a
live channel (a guest reading a published copy and an offline viewer get `no_live_channel` and no call); and the
provider driver's `text_completion_isolation(target)` answers `Some` with no tools, no MCP servers, no file or shell
access, no hooks, in a private empty folder. The default answer is `None`, so every driver that has not proved it is
refused (`provider_not_isolated`) before any call. The model answers one string through `generate_text` with a strict
`{text}` schema, no thread, a 64 KiB prompt cap and a 120 s ceiling. The call goes through
`generate_text_isolated` (default: unsupported), where the driver checks the exact launch it is about to make again,
right before starting it, and refuses when it is not tool-free; that answer maps to `provider_not_isolated` too.

Claude Code is the one driver that proves it today: `completion_isolation()` builds the same argument list its text
generation launches (`--tools ""`, `--strict-mcp-config`, `--permission-mode dontAsk`) and reads it back. When a
managed MCP configuration exists on the machine, Claude omits `--strict-mcp-config` and the proof answers
`mcp_servers: true`, so the bridge refuses it there.

## 4. P4: owner-device offline snapshots

Two key hierarchies, HKDF-SHA256 with different salts, different Rust types and no conversion between them:

- `PublishRootKey` -> `PublishSigningKey` (salt `goat2/artifacts/publish/v1`): manifest HMACs for P2.
- `OwnerDeviceRootKey` -> `OfflineSnapshotKey` per device id and key epoch -> one content key per snapshot (salt
  `goat2/artifacts/offline-snapshot/v1`): ChaCha20-Poly1305.

The whole `OfflineSnapshotHeader` (artifact, version, hash, device, epoch, expiry) is the AEAD's associated data.
`open` checks format, the offline revocation list (fail closed; `retire_epochs_below` revokes a whole key epoch),
expiry, device and epoch, the tag, then the plaintext hash. An offline list is made only by
`RevocationStore::create_offline(dir, key_epoch)`, which refuses an existing folder and retires every epoch below
`key_epoch`; `open_offline` never creates anything, so a lost list or folder refuses every envelope until the owner
makes a new list, which should come with a new key epoch. `resync` keeps a current copy, replaces it when the machine
has a newer version or another hash, and drops it when it is revoked, expired, deleted or its revocation cannot be read.

## 5. Mobile Artifacts

The Library tab gets a third segment (Files, Memory, Artifacts; the first two keep their order). The list splits into
Pinned (artifacts whose versions this phone has read and one is pinned; the list frame carries no pin state) and Recent.
The viewer switches versions, pins and unpins (operate scope; disabled at 25 pins or offline, the host's refusal shown
in words). HTML and SVG render from the version text in the mobile Visualize web view (`about:blank`,
`LIVE_VISUAL_CSP`: no network, inline only, navigation away refused); charts in the native chart; Markdown with the bot
Markdown renderer; Mermaid and code as source. Phones do not load the host render URL: the Pen media proxy does not
carry the frame's CSP header, so a phone also gets no `window.goat.storage` bridge.

The list, version lists and every read text are cached per machine in the hot-shell key-value store (texts keyed by
artifact, version id and content hash; 40 texts, least recently read evicted). Each view says where its text came from:
Live, Cached copy with the time it was saved, or Not available offline.

## 6. Not built yet

- No UI, MCP path or host command creates, serves or revokes a published snapshot, runs an isolated completion or seals
  an offline snapshot; the root keys have no home in the host secret store yet; mobile caches plaintext copies, not
  P4 envelopes. Each needs its wiring slice (the publish design's owner decisions in
  [artifacts-publish.md](./artifacts-publish.md) section 7 still apply).
- Drivers other than Claude answer `None` to the isolation proof.

