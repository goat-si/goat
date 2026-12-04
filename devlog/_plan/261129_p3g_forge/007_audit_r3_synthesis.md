# 007 — A3 produces one replayable watch-commit design

A3 was the third failed round and caused a real return to P. Its three High and two Medium findings
are accepted and recorded in the continued review task. The owner also explicitly resolved the guide
authority conflict: lane E's fail-closed policy replaces the owner's earlier dock sentence. A guide
approval/question is refused immediately, ends failed, and shows “The guide run asked for permission;
guides only read. Try again or write the guide by hand” with View log. It never opens a dock request.

The architect's formal-P proposal is accepted with these main decisions:

| ID | Main disposition |
|---|---|
| P3G-W1 | Both input.accepted/react and snapshot/note commits reference one small `WatchProgressCommit` and use the same `apply_watch_progress_commit` fold/store transition. Cancellation IDs are not copied into either commit. |
| P3G-W2 | Cancellation IDs are operations in the canonical chunk payload. After durable commit, bounded derived cancellation-part frames go immediately before the commit line on the ordinary thread subscription. Web/fakeHost stage and verify all parts, then apply cancellation + commit in one update. Replay reconstructs parts through a ThreadStore read-at-commit seam or resets without advancing past the commit. |
| P3G-W3 | Pending indexed batches are serialized in Fold/checkpoint/card, restored without discard and completed by tail chunks/commit. Only a new-ID replacement after durable-tail replay fences an incomplete old batch. Existing FOLD_KEYS stay unchanged. |
| P3G-W4 | Canonical raw progress is at most 10,000,000 bytes, base64 split into <=32,768-byte encoded events, <=2048 chunks/67,108,864 aggregate encoded bytes. Commit events stay <=65,536 bytes and wake/note <=4 KiB. Cancellation parts have independent count/byte/part limits. |

Current docs remove the old external reauthorization wording and the unconditional phase-5 UI
continuation. Only `PullRequestActionOrigin::UserPanel` auto-continues on resolution; AgentThread
uses its existing answer input; both permit explicit Continue with the same fold arbitration.

The same architect reflects on rev-7 before the same reviewer performs the next A audit. No
production source was edited during P.
