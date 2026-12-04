# 006 — A2 closes host reachability and encoded-progress gaps

The same reviewer's A2 task returned FAIL with four High and two Medium findings. All six are
accepted and recorded in that continued task's review ledger. Rev-5 makes these changes:

1. **Guide MCP isolation:** `SessionSpec` adds a disabled tool-access mode supported by the guide
   driver. No MCP endpoint/token is created or injected. Host grant issuance also refuses
   ReviewGuide and a deny-all grant policy rejects direct goat_call/thread.start/request.ask/PR or
   other effects if a token somehow appears. Driver and host tests are both required.
2. **Outside clients:** owner explicitly deferred them to Part 10 with a fixed capability_denied
   (“Outside MCP clients get PR writes with accounts and client sessions, Part 10”). No session
   issuer, targetThreadId, outside dock route or positive outside write is built. Every outside PR
   write fails before reservation/log/provider effects and docs/parity records the difference.
3. **Approval origins:** `PullRequestActionOrigin::UserPanel|AgentThread` is persisted in the
   binding. Actor and HostClient branch on it: UI auto-continues only UserPanel; the existing answer
   input is reused only AgentThread; Continue is an explicit shared alternative. Outside actions
   never open a request. Tests exercise each independently and their concurrency.
4. **P5-P dependency:** WP4 waits for P5-P's posted landed head containing `crate::projects::`.
   The bound goalplan decision `p5p-projects-landed` links WP4/WP6. No adapter compiles against an
   absent module and no substitute project service appears. The final real guide scenario also
   requires verified repository_identity.
5. **Queue consumers:** a watch commit records `cancelledWakeInputIds`; its actual log line is
   delivered on the ordinary thread subscription, independent of PR-tab visibility. Both
   apps/web/src/host/store.ts and fakeHost.ts remove those inputs when applying that line. Fold does
   the same for replay. Live-with-PR-closed, reconnect, fakeHost and checkpoint tests compare the
   exact queue. Admission still rechecks watch generation/head. Scoped PrChanged carries PR data,
   but is not the cancellation transport.
6. **64 KiB events:** arbitrary watch progress is encoded as `pull_request.progress` chunks, each
   at most 32 KiB encoded, with a batch id/index/count and a canonical SHA-256. A small
   `input.accepted` (react wake) or `pull_request.snapshot` commit (note/ignore/ordinary sync)
   names the batch/digest/count and carries only bounded wake/note text. Fold stages chunks without
   visible progress and atomically applies progress + queue/note/cancellations only on a complete
   verified commit. Incomplete/stale batches never advance a watermark and are replaced by a fresh
   read. Up to 2048 chunks/64 MiB encoded and 10,000,000 raw bytes are supported; overflow is a fixed failed read, never
   truncation. Exact encoded-boundary, multi-chunk remark IDs, crash-before/after-commit, corrupt/
   missing-chunk and checkpoint tests are required. Existing nine FOLD_KEYS remain unchanged.

The outside-client deferral supersedes the exploratory rev-4.2–4.4 external approval routing; those
historical paragraphs are removed from current phase docs rather than leaving unreachable scope.

Rev-5 reflection found cancellation visibility and escaping/count issues. Rev-6 moves cancellation
delivery to thread-log lines and caps raw progress at 10,000,000 bytes with 2048×32 KiB (64 MiB)
encoded capacity, which covers six-byte-per-raw-byte worst-case JSON escaping plus bounded metadata.
