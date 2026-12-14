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

## Implementation and proof

Tests `a1a030a8c7` and `e57c6f50ac`, fix `cd518f8eda`. Merged the unrelated terminal update
`654735a28b` at `6f0917891c` before final checks. The timeline supplies the owner independently of
the resource. The mint checks scoped keys and raw ids before either path branch. Only local threads
try alternate project roots. Peer media errors use the existing file error translations.

- Observed with `pnpm --filter @goat2/web test src/timeline/assetUrl.test.ts src/timeline/remoteMarkdownMedia.test.tsx`
  on baseline production code after targeting the actual link button and preloading the deferred viewer:
  10 failures, 24 passes. Both paths made zero requests. An in-workspace mismatch reached the wrong peer.
  The intermediate mint fix also exposed an inline hook override, then a malformed-key local fallback.
  Both failed individually before their guards. Final focused runs passed 34/34 and 114/114 including
  the adjacent asset, atom, routing, file-link, dialog and conversation tests.
- `cargo test --locked -p goat2-host-assets --lib host_media` passed 3/3. A disposable extension of
  `crates/goat2-host/tests/remote_thread_view.rs` used Mesh, a thread on B and a socket and HTTP
  server on A. It verified byte equality for two out-of-root PNGs and a sibling SVG. The owner refused
  an env file, SSH file and symlink to it, fake PNG, text, missing file and parent traversal. The
  existing thread-referenced download policy is unchanged. No Rust change needed.
- Chromium with the Playwright provider mounted V1BotMarkdown on a scoped card. A temporary test
  adapter forwarded workspace requests to the two-host fixture by WebSocket. Both themes decoded
  the sibling inline image and clicked temporary PNG at 512 by 512. The viewer minted again on
  mount with the same owner. No error toast.
- Mobile at `22ac3c23ee` passes its runtime id through `apps/mobile/src/lib/markdownMedia.ts:122`.
  `apps/mobile/src/features/threads/thread-feed/useThreadFeedMarkdown.tsx:217` skips local metadata
  for remote media. `packages/client-runtime/src/goat2/mediaMethods.ts:325` preserves safe absolute
  media and `packages/client-runtime/src/goat2/wire.ts:653` separates machine and id. The mobile RPC
  and media-source suites passed 33/33. A temporary extension of the remote RPC case verified both
  absolute paths on the outbound frame. No matching mobile bug.
- NOT RUN: physical machines from the report, mobile device UI, full Rust workspace and release CI.
  Final SHA checks and the two independent verdicts belong in the PR to keep the reviewed SHA fixed.

## Review follow-up

The first review of `8b1e924125` found a Pool bot collision. `apps/web/src/app/BotChat.tsx:145-158`
subscribed with the scoped key but passed a raw id to the timeline at line 668. With a local card of
the same id, both requests went local. With another peer first, the click went to that peer and the
inline mint was ambiguous. The original component tests began with a scoped ref and missed this caller.

Regression `47a836419c` mounted BotChat with both collisions. Rerunning the full assertions against
the previous BotChat gave two failures and one pass. Reusing the subscription key for the timeline,
find and older pages gave three passes, including the rendered inline image and clicked dialog.
The five bot suites passed 34/34. A Chromium run in both themes also mounted the real BotChat and
HostClient with a same-id local card, forwarding its asset frames to the two-host fixture. All three
requests (inline, link and viewer) named the remote owner. Web typecheck and lint passed.
