# 009 — A5 restores frozen-log compatibility and completes host routing

A5's three High and one Medium findings are accepted and recorded. Rev-8.2 makes these repairs:

1. Do **not** add InputSource::Watch. Watch inputs use existing `InputSource::System`, explicit
   Followup and the existing continuation-prefix rule to preserve Stop hold. Additive optional
   `pull_request_wake` metadata is accepted by old readers; fixtures exercise both the event and a
   checkpoint containing a queued watch input on the old schema.
2. The same optional watch metadata is preserved on `QueuedInput`: watch id, startedAt, generation,
   head, fingerprint, WatchProgressCommit reference and deterministic clientRequestId. Fold conversion
   and checkpoints retain it, so admission recheck/dedupe still works after earlier lines compact away.
   Watch metadata, not a new source tag, enables start-admission/scheduler branches.
3. `crates/goat2-host/src/ws/mod.rs` destructures VcsDiff/VcsPatch with pull_request and passes it
   through changed serve_diff/serve_patch signatures into CheckpointService's PrDiffSource. Real WS
   tests cover both frames, missing source/target and patch-path allowlisting.
4. The overview's non-goal now names the P3-D-approved exception: only the accepted review seam,
   DiffPanel adaptation and PrDiffSource interface are edited by P3-G, with P3-D review. Renderer/
   worker ownership remains P3-D's.

The same architect reflects on these interface/persistence corrections before the same reviewer
re-audits. No production source is edited in A.

Rev-8.2 reflection found that the continuation prefix also triggers stale-engine cleanup. Rev-8.3
uses a distinct `watch:` request prefix, an explicit watch-metadata exemption from System Stop-hold
release, and exclusion from stale-session cleanup. Tests preserve a watch through restart/compaction
while still dropping a genuine stale engine continuation.
