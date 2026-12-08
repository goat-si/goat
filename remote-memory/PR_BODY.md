## Summary

On Settings > Memory with another machine selected, the page used to show only the scoped memory toggles and a notice that files, history and maintenance run on that machine. With this change the home window opens that machine's whole Memory page: its live status, files (read, edit, create, remove, forget), search, history and revert, dreams (run, cancel, review the pending proposal), sync now, compact, index rebuild, semantic actions and the effective prompt preview. That machine's memory store does the work and keeps the files. Storage is not part of this PR (it landed in #4375).

- **Contracts:** every Settings > Memory frame gains a closed optional `machine` (`subscribe_memory` and the 17 `memory_*` commands the page sends). `memory_turn_receipt` stays thread-scoped. Adds `host_status.remoteMemory`; TS and schema regenerated.
- **Capability `ui_remote_settings.memory/1`:** the home host sends these frames only to an owner that advertises it. Older owners get `remote_outdated` before anything is sent.
- **Owner side:** the frames run through `PeerRpcBody::UiSettings` as the person's own commands. Mutations (write, forget, remove, revert, dream, sync, compact, rebuild, semantic) use the per-sender keyed dedupe, so a retry replays its first answer. Replies pass the host redaction and the peer secret filter.
- **Trust:** `ManageSettings`, and every memory frame also needs `ControlThreads`: memory is the person's notes and agent context on that machine, so it takes the same trust as starting a thread there. Phones get `LocalUiOnly` for every machine-targeted memory frame.
- **Hidden values:** a page shown through the filter displays a value kept from other machines as `[REDACTED]`. Saving that view would write the mark over the value, so the owner refuses a remote save to a page holding such a value ("edit it on the machine it is on"); a retry that repeats the page's current text still replays. The memory store already refuses secret-shaped text on write, so this covers pages edited on disk there and values only that machine knows.
- **Live status:** the home host reads the owner's filtered status snapshot every 3 s while the page is open and sends `memory_status` when it changed. No event stream crosses Pen 2; unsubscribing stops the reads, and a refusal ends the feed with an error.
- **Web:** `RemoteMemoryClient` scopes the page's memory commands and its memory toggles (`update_settings` with `machine`) to that machine. It refuses any other command at home, so nothing falls through to this machine. The bot list is empty for another machine, since this window's bots run here and their memory isolation belongs to Bots & Channels. Open Folder copies the path, since the folder is on the other disk. An older home host keeps the notice.

## Verification

- `cargo test -p goat2-host --test remote_memory`: 6 passed, two hosts over loopback Pen 2.
  - The status feed comes from B. A write, read and list from A land on B, a new page shows up in B's live status at A, a retry replays, and nothing lands in A's store.
  - A save from A over a page on B that holds a hidden value is refused, and the value stays on B. This test is red without the fix.
  - Without `ControlThreads`, reads, writes and the status feed are refused. Without `ManageSettings`, reads and writes are refused.
  - Workers, voters and phones are refused, and the frames are `LocalUiOnly` on a phone socket. An owner without the capability answers `remote_outdated`.
- `goat2-contracts` (round trip and drift), `goat2-host-peer`, `goat2-host-core --lib remote`, `command_value_stays_small`, `goat2-host-ws`, and `goat2-host` `remote_settings`, `remote_devices`, `remote_computer_use`, `remote_storage`, `remote_skills_mcp`, `memory_tools`, `memory_sync_pen2` and `admission`: pass.
- `cargo clippy ... --all-targets -- -D warnings` on the touched crates: clean.
- `apps/web` `src/settings/memory/`: 79 passed. `MemoryRemote.test.tsx` (3) is red on base: today the page shows the notice and sends no frame for the machine.
- `pnpm -r typecheck` and `pnpm check:ratchets` pass.
- **Local Terra xhigh review:**
  - Round 1, P1: the hidden-value overwrite above. Fixed.
  - Round 2: APPROVE. Its P2 is fixed forward: a remote save without a base revision could still race a local edit that adds a hidden value between the guard's read and the write.

GOAT 1 also has a memory move between scopes (`apps/web/src/components/settings/MemoryMoveControl.tsx:23` at 916b5ccc1b2). The GOAT 2 page has no move control locally either, so it is not part of this remote slice.

NOT RUN: a live two-machine run in the packaged app; the full workspace suite.
