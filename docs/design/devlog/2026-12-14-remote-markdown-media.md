# Remote Markdown media previews

## Plan and audit

Base `22ac3c23eebe311b76c8cf03de83a6bcbd9657f3`. A remote user reported an outside-workspace
toast for an absolute PNG link. Reproduce both the link and inline image through ChatMarkdown with a
scoped card and a same-id local card. Reject mismatched owners before any workspace or media request.
Preserve the raw-id callers, local project lookup, safe path checks and host capability URL handling.
Test owner refusal messages and keep the local reveal fallback local. No wire or permission changes.

- At this base `apps/web/src/timeline/V1ThreadTimeline.tsx:459` scopes remote refs.
  `apps/web/src/timeline/assetUrl.ts:301-311` compares their keys to a raw card id.
  GOAT 1 at `916b5ccc1b2:apps/web/src/components/chat/ExpandedImagePreview.tsx:45-85`
  resolves media through its environment. GOAT 2 needs its own machine key at this boundary.
- Trace the peer frame through `crates/goat2-host-peer/src/rpc.rs:360`,
  `crates/goat2-host-ws/src/ws_remote/remote_panel/mod.rs:255` and
  `crates/goat2-host-assets/src/assets/host_media.rs:615`. Verify the owning host serves safe
  media and rejects sensitive, non-media and traversal inputs. Audit mobile's separate wire mapping.
- Run focused Vitest, Chromium in both themes, typecheck, lint, ratchets, entry and discipline gates.
  Two independent reviews must clear the final commit before opening the PR.
