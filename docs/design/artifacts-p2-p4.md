# GOAT Artifacts P2-P4 and mobile Artifacts

Status: links (P2), `window.goat.ai` (P3) and the web's offline copies (section 4.1) are in the product since
2026-12-25. The encrypted owner-device envelopes of P4 (section 4) are a library without a caller. Retired
devlogs, in history: `git show 1ad71be510c:docs/design/devlog/2026-12-10-artifacts-p2-p4-mobile.md` (cores and mobile)
and `2026-12-25-artifacts-p2-p4-wiring.md` (wiring).

## 1. What exists

| Part | Where | Reached from |
|---|---|---|
| P2 published snapshots (redaction review, immutable copies, fail-closed revocation, publish switch) | `crates/goat2-host-assets/src/artifact_snapshot/published.rs`, `revocation.rs`, `keys.rs`; links and guests `crates/goat2-host-gateway/src/gateway/artifact_shares.rs` | `artifact_share`, the viewer's Share control ([artifacts-publish.md](./artifacts-publish.md)) |
| P3 `IsolatedTextCompletion` | `crates/goat2-host-assets/src/artifact_ai.rs`; driver proof `EngineFactory::text_completion_isolation` (`goat2-engine-api`), implementations in `text_generation.rs` of `goat2-engine-claude` and `goat2-engine-codex`; consent and limits `artifact_ai/gate.rs`; route `artifact_render/ai.rs` | `window.goat.ai` in an artifact that declares `ai` |
| P4 owner-device offline snapshots | `crates/goat2-host-assets/src/artifact_snapshot/offline.rs`, `keys.rs` | tests only |
| Records and refusal codes | `crates/goat2-contracts/src/artifact.rs` (`PublishedSnapshotRecord`, `OfflineSnapshotHeader`, `ArtifactSnapshotErrorCode`, `ArtifactSnapshotTransport`); not on the UI socket, not codegen roots | the cores |
| Pin a version | `artifact_set_pinned` client frame, host-core handler, phone policy `orchestration:operate` | desktop socket, phone over Pen |
| Mobile Artifacts | `apps/mobile-ios/Sources/Features/Artifacts/`, `apps/mobile-android/app/src/main/java/si/goat/mobile/features/artifacts/` | the phone apps |

## 2. P2: published snapshots

1. `scan(title, text)` runs the shared secret ruleset (`goat2-secret-redaction`) line by line, plus a home-folder path rule
   (`/Users/<name>`, `/home/<name>`, `C:\Users\<name>`, JSON-escaped too). It reports findings by line and builds the text
   a publish would upload; it never rewrites silently. `review_sha256` hashes (source hash, findings, published title, published hash).
2. `PublishedSnapshotStore::create` refuses, writing nothing, unless the text matches the version's
   `contentSha256`, the artifact does not declare `ai`, the lifetime is 1 ms to 90 days and an `OwnerReview` carries
   this exact `review_sha256`. It writes `content.txt` (the redacted text, its own `publishedContentSha256`),
   `manifest.json` and an HMAC of the manifest into a staging folder and renames it to `snapshots/pub_<128-bit id>/`.
   A second publish of the same version is a new snapshot; nothing is ever rewritten.
3. `serve` checks, in order: the revocation list (fail closed), the manifest HMAC, expiry, the content hash.
4. `revoke` writes the revocation first, then deletes the copy, so a copy that fails to delete is still never served.
5. The record's `transport` is always `tls_not_e2ee`; `ARTIFACT_PUBLISH_TRANSPORT_LABEL` is the person-facing words.
6. `PublishGate`: off by default. `GOAT2_ARTIFACTS_PUBLISH_ENDPOINT` may name an `https` URL without credentials;
   without one `target()` answers `publish_not_configured` and links are local to the machine. The cores contain no
   network client: the address only names where the owner's own proxy reaches the guest listener.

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

Claude Code and Codex prove it today. For Claude Code, `completion_isolation()` builds the same argument list its text
generation launches (`--tools ""`, `--strict-mcp-config`, `--permission-mode dontAsk`) and reads it back. When a
managed MCP configuration exists on the machine, Claude omits `--strict-mcp-config` and the proof answers
`mcp_servers: true`, so the bridge refuses it there. Codex reads the `codex exec` arguments it would launch the same way,
and answers `None` when the instance's launch arguments may bring a tool back.

The host also asks the Google Workspace AI-transfer policy before each call, about the exact model it is
about to use. An artifact counts as holding what its chat holds, or the mark kept for it when that chat is
gone. A model that may not receive this data is refused (`google_ai_transfer_blocked`) before any call, and
the bar over the artifact says why.

### 3.1 `window.goat.ai`

An HTML artifact that declares `ai` gets `complete(prompt)`, `json(prompt, schema)` and `limits()`. The frame sends a call
to its shell on its bridge port. The shell (`apps/web/src/artifacts/ai/aiSession.ts`) adds the bridge handle, which the
frame never sees, and posts it to `/api/artifacts/ai/{op}`. A person's `allow`, `stop`, `pause` and `resume` come from the bar
over the artifact, and the shell drops them when a frame sends them. A phone or hosted window needs
`orchestration:operate` for everything except `status` and `limits`. A shell asks for the bridge only when
`host_status.artifactAi` is set, because an older host refuses the unknown field.

The gate (`artifact_ai/gate.rs`) keeps consent and usage in one file, and one it cannot read means paused, with no consent.
A call is written down before the model runs.

| Limit | Value |
|---|---|
| Calls of one artifact | 6 a minute, 100 in 24 hours, one at a time |
| Bytes of one artifact, prompts, schemas and answers | 1 MiB in 24 hours |
| The same prompt | 3 times in 10 minutes |
| Calls of the machine at once | 2 |
| Prompt, schema, answer | 64 KiB, 16 KiB, 256 KiB |

A running call ends when the person stops or pauses AI, when a newer frame replaces its own, and when its window closes.
Consent covers later versions of the artifact, and the bar says when the version changed since. Deleting the artifact
ends its consent.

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

### 4.1 Offline copies on the web

`apps/web/src/artifacts/offline/` keeps the latest version of artifacts a person opened, for artifacts that live elsewhere:
on another machine, or on any machine for the hosted web. The copies are the plain text `artifact_read_text` answered,
checked against its `contentSha256` when saved and when read, in this browser's IndexedDB.

- **64 MiB.** Each copy costs its UTF-8 text and metadata. A put reads every entry, evicts and writes in one readwrite
  transaction, so two tabs never pass the cap together. Expired copies (30 days) go first, then the least recently used,
  and equal uses by key. One copy per artifact.
- **Invalidation.** The client listens to every machine with copies (`watchArtifactUpdates`), whether or not a view shows
  its artifacts: a delete or a newer version drops the copy. When a feed starts, all copies of that machine are asked
  about in pages of 25, the ones checked longest ago first.
- **Whose.** Copies belong to the signed-in account. A temporary web session saves nothing. Signing out deletes the
  database and leaves a mark that every window reads inside its write, so no window saves a copy for a sign-in from before it.
- **Fallback.** Without IndexedDB nothing is saved and nothing else changes. When the browser gives less than the cap, the
  less used half goes and the write is tried once more.
- **Reading.** The viewer shows the copy when the artifact's machine is out of reach, and the screen for "every machine is
  offline" lists all copies. HTML runs in the same sandboxed frame page with no bridge.

## 5. Mobile Artifacts

> Status 2027-01-02: this section describes the React Native app, which was removed on 2026-12-23. The native iOS and
> Android apps have their own Artifacts screens (section 1).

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

- Nothing seals a P4 envelope: the web and the phones keep plaintext copies, protected by the browser profile or device.
- What sharing leaves open is in [artifacts-publish.md](./artifacts-publish.md) section 6. The phone apps have no
  `window.goat.ai`, because they do not load the host's render route.
- Drivers other than Claude and Codex answer `None` to the isolation proof.

