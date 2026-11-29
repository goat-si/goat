# Thread title regeneration

`regenerate_thread_title` is a closed command. The host writes the pending `thread.changed` before answering `command_result`; the answer records the request, not the completion. The current real host returns `not_available` through normal command deduplication until the title service is wired.

The pending record is `titleRegeneration {requestId, startedAt}`. Completion writes `lastTitleRegeneration {requestId, outcome, message?, completedAt}`; `renamed` also writes `title` and `titleSource: auto` in the same event. Only a matching completion clears pending. A stale rename is refused; a stale failed or unchanged result updates only the last result. The store persists these fields in cards and checkpoints. On host restart a pending request is completed once as failed with `The host restarted before the title was generated.`

An explicit regeneration can replace a person's title. Automatic first-message title generation never overwrites `titleSource: person`. The host owns the 120-second generation deadline; timeout writes a failed completion with `Title generation took longer than two minutes.` Provider failure writes `Title generation failed.` The timeout covers generation, not the completion write. See `PROVENANCE.md` for pinned v1 sources.
