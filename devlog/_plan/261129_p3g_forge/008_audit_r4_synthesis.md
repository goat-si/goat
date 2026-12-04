# 008 — A4 connects integrated consumers to real execution

A4 found two High issues on the integrated head; both are accepted and recorded. Rev-8 makes these
changes:

1. **PR Code:** P3-G proposes optional `DiffPanelProps.pullRequest` and PR identity through
   `goat2DiffPreviewInput`/`vcsDiff`/`vcsPatch`. The PR wrapper forces DiffScope::Pr without
   changing another tab's stored selection. P3-G owns provider data; P3-D owns renderer/store review.
   The bound `p3d-pr-code-seam` decision gates WP5 until P3-D chooses implementation ownership.
2. **Watch actor:** a provider reader sends `Msg::WatchCommit` to the thread actor. The actor
   rechecks generation/head/fence and commits through store validation. A reacting commit enters
   `accept_with` with its progress reference, then uses existing startsRun/busy/maybe_start logic;
   snapshot/note commits publish without starting work. Watch inputs use a distinct persisted source
   and deterministic id, never release a Stop hold, and restart uses the accepted fold state.

Actual host tests require an idle watch wake to start one new engine run, an active thread to queue
without interruption, Stop-held to remain stopped, and restart/compaction to preserve one admitted
wake. Store-only tests no longer count as wake proof.

Rev-8 reflection additionally requires explicit `InputMode::Followup` and Watch in admits_start/
scheduler branches: the integrated code otherwise admits only User/System and might steer an active
thread. Tests use a Steer-mode active thread and assert persisted startsRun for idle/active/Stop.

P3-D accepted the narrow edits for P3-G with P3-D review and clarified Code opens the Changes PR
scope. The decision is now decided with the exact vcsDiff/vcsPatch, PrDiffSource, prScope and
openChangesForPullRequest interface; no second DiffPanel or unconditional UI action is planned.
