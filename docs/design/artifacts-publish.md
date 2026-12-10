# GOAT Artifacts: public publishing (design, not built)

Status: design recorded by lane ART-UX (owner direction 2026-12-08, item 2b). Nothing in the product publishes
yet: no button, flag, endpoint or MCP path exists, and none may be added before this design is built end to end
(AGENTS.md: no built-but-unwired stubs). Private viewing of one's own artifacts on the hosted web is a different,
shipped path ([artifacts-p1d.md](./artifacts-p1d.md) section 6): it reads the owning machine live through the Pen
relay and keeps nothing anywhere else.

Update 2026-12-10: the host-side core of a publish (redaction review, immutable snapshot, fail-closed revocation, an
off-by-default endpoint switch with no network client) is a library in `goat2-host-assets`
([artifacts-p2-p4.md](./artifacts-p2-p4.md) section 2). No product path calls it yet.

## 1. What publishing is

Publishing makes **one pinned version** of an artifact readable without the owning machine: an immutable snapshot of
that version's text, uploaded once to object storage and served from a separate sandbox domain.

- **Snapshot, not a mirror.** A publish copies the bytes of version N (its `contentSha256` is checked before and after
  upload). Later versions never change a published link; publishing again makes a new snapshot with a new id.
- **Pinned.** The published version is held in the store (`hold_count`, P1-A section 4) so retention never prunes it
  while a published copy exists; unpublishing releases the hold.
- **Unpublish deletes the copy.** The object and its index row are removed from storage; the link answers 404 after
  that. Nothing is kept for "undo".

## 2. Where it runs

| Part | Where | Notes |
|---|---|---|
| Object storage | Cloudflare R2 bucket, private | objects are never public on R2 itself |
| Serving | a small Cloudflare Worker on a **separate sandbox domain** (not `trygoat.ai`, not the hosted web origin) | so a published document can never reach the hosted web's cookies, storage or origin |
| Upload and delete | the owning machine's host, through an account-authenticated call to the Worker | the hosted web and phones never upload |
| Index | per account: snapshot id, artifact id, version, sha256, visibility, created, bytes | quota and listing |

The Worker serves a snapshot with the same frame policy the host's render route uses: the Visualize sandbox CSP
(`HTML_CSP`, no network, inline only), `sandbox allow-scripts allow-forms`, every powerful feature denied
(`FRAME_PERMISSIONS_POLICY`), `nosniff`, `no-store` for private links.

## 3. Visibility

- **Private to me**: the Worker answers only a request carrying the owner's account session for that domain.
- **Anyone with the link**: an unguessable snapshot id (128 bits) in the URL; no listing, no search, `noindex`.

Both are set per snapshot and can be changed or revoked (unpublish) at any time.

## 4. Safety before upload

A publish is refused, and nothing leaves the machine, when:

- the text matches the shared secret ruleset (`goat2-secret-redaction`, the same one tool output goes through) or a
  home-directory or absolute local path pattern (a scan that reports, never silently rewrites);
- the artifact declares capabilities a published copy cannot have: `storage` (a snapshot gets **viewer-local storage
  only**: `window.goat.storage` in a published page keeps data in that viewer's browser, never on the owner's machine),
  `ai` and `offlineSnapshot` are off;
- the account is over its quota (count and bytes per account, decided before upload).

## 5. Who can publish

Publishing is a **person-only action**: a click in the artifact panel's header (the seam is the viewer's header actions,
`ArtifactViewer.tsx`), confirmed with the scan result shown. Agents get no publish path: the planned MCP paths
`artifact.share` / `artifact.unshare` (named in [artifacts-p1a.md](./artifacts-p1a.md)) are **read-only for agents**
(an agent may ask whether a version is published, never publish or unpublish), and the UI command that publishes is
refused from runs, phones and remote callers the way `artifact_render_open` is refused to runs.

## 6. Seams (where it plugs in)

- `ArtifactCapabilities.share` (`crates/goat2-contracts/src/artifact.rs`): the record's flag that a published copy
  exists; it stays `false` until this design ships.
- Store holds (`goat2-host-store` artifacts `hold_count`): the pin of a published version.
- `artifact.share` / `artifact.unshare` (P2 in artifacts-p1a.md): agent-visible status only, per section 5.
- The panel header (`ArtifactViewer.tsx` `actions`): the person's Publish / Unpublish control.

## 7. Not decided yet

The sandbox domain name, the Worker's auth for private links (cookie on the sandbox domain vs signed short-lived
URL), quota numbers, and how a phone shows a published link. Each needs an owner decision before build.
