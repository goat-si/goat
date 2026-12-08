# Remote Settings > Memory over Pen 2

## Goal

Owner direction (coordinator page split): Settings > Memory (Storage excluded, it landed in #4375) works for any
machine of the mesh from the home window. On another machine the page showed only the scoped memory toggles and a
notice that files, history and maintenance run on that machine.

Baseline: origin/goat2 `c8bca99c36` (after #4431 Devices).

## Design

- Contracts: every Settings > Memory frame gains a closed optional `machine`: `subscribe_memory`,
  `memory_list_files`, `memory_read_file`, `memory_write_file`, `memory_search`, `memory_forget`,
  `memory_sync_now`, `memory_compact`, `memory_rebuild_index`, `memory_dream_now`, `memory_cancel_dream`,
  `memory_dream_pending`, `memory_dream_resolve`, `memory_list_history_runs`, `memory_revert_run`,
  `memory_remove_file`, `memory_semantic_action`, `memory_effective_prompt`. `host_status.remoteMemory`.
  `memory_turn_receipt` stays thread-scoped (a thread on another machine already reads it through its thread).
- Capability `ui_remote_settings.memory/1`, `RemoteMachineSurface::Memory`, `remote_outdated` before send.
- Owner: the frames run through `PeerRpcBody::UiSettings` (`ManageSettings`) and every memory frame also needs
  `ControlThreads`: memory is the person's notes and agent context on that machine, so it takes the trust of
  starting a thread there. Mutations use the per-sender keyed dedupe (a retry replays). Replies pass the peer
  filter. Phones: `LocalUiOnly` for every machine-targeted memory frame.
- Live status: the home host reads the owner's status snapshot (filtered) every 3 s while subscribed and sends a
  `memory_status` frame when it changed; unsubscribing stops it; a refusal ends the feed with an error.
- Web: `RemoteMemoryClient` scopes the page's memory commands and its `update_settings` toggles to the machine and
  refuses anything else at home (nothing falls through to this machine). The bot list stays empty for another
  machine (this window's bots run here; their memory isolation belongs to Bots & Channels), and Reveal in Finder
  becomes Copy path (the folder is on the other disk). An older home host keeps the notice.

## Review

Terra xhigh round 1 (P1): a page read through the filter shows a hidden value as `[REDACTED]`, and saving it from
another machine would write that mark over the value. Fix: the owner refuses a peer's write to a page that holds a
hidden value unless the write repeats the page's current text (a retry of a landed save replays).

## Check

- `cargo test -p goat2-host --test remote_memory`: 6 passed (a page on B holding a value the filter hides is not
  overwritten by a save from A, red before the review fix; status feed from B, write/read/list on B, a new page
  updates the live status, a retry replays, nothing lands in A's store; without `ControlThreads` reads, writes and
  the status feed are refused; without `ManageSettings` refused; worker/voter/phone roles refused; `LocalUiOnly`;
  older owner `remote_outdated`).
- `apps/web` `src/settings/memory/`: 79 passed; `MemoryRemote.test.tsx` (3) is red on base.
