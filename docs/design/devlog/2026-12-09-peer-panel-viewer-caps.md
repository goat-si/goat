# Peer panel stream live view viewer caps (Part 6A-4 follow-up)

## Goal
A person watching this machine's live views over Pen 2 (`/mesh/panel_stream`) is held to the same
limits as the local UI socket: at most 4 live previews per stream and 16 per host, counted together
with local viewers, with the same `preview_viewer_limit` error. Slots free on replace, unsubscribe,
revocation and stream end.

## Baseline & Audit Evidence
- Baseline `origin/goat2` a7fdfe167a (observed).
- Inferred from reading code at a7fdfe167a: `crates/goat2-host-ws/src/ws/mod.rs` caps local
  `SubscribePreviewFrames` (`MAX_PREVIEW_SUBS_PER_CONNECTION`, `MAX_PREVIEW_SUBS_PER_HOST`,
  `PreviewHostSlot` on `LIVE_PREVIEW_SUBS`, landed in #4625); the peer arm in
  `crates/goat2-host-ws/src/ws/peer/panel_stream.rs` checked neither cap.
- Also found: the peer `SubscribeArtifacts` arm replaced a subId without clearing its preview entry,
  which would have left a stale viewer counted against the new cap.

## Decisions
- New `crates/goat2-host-ws/src/ws/peer/preview_viewers.rs` (`PeerPreviewViewers`) owns the stream's
  preview entries; each holds a `PreviewHostSlot` from the local socket's counter, so local and peer
  viewers share one host budget and dropping an entry or the whole set frees the slot.
- The stream removes any old subscription under the same subId before reserving, like the local
  socket, so a replace never counts twice.
- Error reason and both messages are shared constants in `ws/mod.rs`, used by local and peer.
- The preview arm checks the per-stream viewer cap before the stream-wide panel subscription
  limit (`MAX_PEER_SUBSCRIPTIONS`, also 4), so a fifth new live view gets `preview_viewer_limit`.
- A `SubscribeSettings`/`SubscribeProviders` frame frees a preview entry under the same subId only
  when settings access passes (the handler replaces the sub only then). Before this, a refused frame
  dropped the entry while the preview kept streaming, which would have let a peer slip past both caps.

## Branch & commits
- Branch `goat2_peer_panel_viewer_caps`: a38e5d396a (caps), then the review fix commit on top.

## Verification
- Observed: tests in `preview_viewers.rs` failed before the fix (5th viewer accepted; replace at cap
  let a 5th through; `new()` used an unlimited host cap) and pass after.
- Observed on the branch tip: `cargo fmt --check` clean; `cargo clippy -p goat2-host-ws -p goat2-host
  --all-targets --locked -- -D warnings` exit 0; `cargo test -p goat2-host-ws` 266 passed, 0 failed;
  `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts` 0 findings.
- Review: one read-only round (Grok 4.7) on a38e5d396a: one P1 (the settings/providers refusal above)
  and one P3 (fifth viewer got `bad_frame`); both fixed.
- NOT RUN: an end-to-end peer preview test over a real mesh link (no existing harness drives a peer
  live frame hub); the caps are proven on `PeerPreviewViewers`, which the stream uses directly. The
  settings/providers guard has no automated test for the same reason.
- NOT RUN: a second review round on the review fix.
