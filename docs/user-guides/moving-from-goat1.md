# Moving Your GOAT 1 Threads to GOAT 2

GOAT 2 can bring your GOAT 1 history with it: projects, threads, messages, tool calls, file changes, subagent threads and attachments. GOAT 1's data is only read, never changed, so you can keep using GOAT 1 or delete it later.

## Import

With GOAT 2 running, run:

```
goat2 import goat1
```

GOAT 2 looks for GOAT 1 in `~/.goat/desktop/userdata`, then `~/.goat/desktop-nightly/userdata`. To import from another folder, name the GOAT 1 `userdata` folder (the one that holds `statev2.sqlite`):

```
goat2 import goat1 --from /path/to/goat1/userdata
```

- `--dry-run` shows what would be imported and changes nothing.
- `--json` prints the report as JSON.

Quit GOAT 1 before importing. If GOAT 1 is writing its database while GOAT 2 reads it, the import stops before anything is added (threads or projects) and asks you to quit GOAT 1 and run it again.

## What comes over

| GOAT 1 | In GOAT 2 |
|---|---|
| Projects | The GOAT 2 project with the same folder, or a new project when the folder still exists |
| Threads | Threads with the same title, times and archived state |
| Messages, reasoning, commands, file changes, plans, searches, tool calls, errors | The same rows in the thread |
| Approval and question prompts | History rows; they can no longer be answered |
| Subagent threads | Threads linked under the thread that started them |
| Side chats | Side chats beside their main thread |
| Attachments | Copied into the thread (files up to 64 MB) |

Imported threads are history: their next message starts a fresh agent session, so the agent does not see the old conversation by itself. Ask it to read the thread, or paste the part it needs.

## What stays behind

- Threads you deleted in GOAT 1.
- What GOAT 1 itself no longer shows: turns undone by a rollback, and queued messages that never ran.
- Checkpoints (file snapshots), secret prompts and hand-off prompts.
- Tool history of threads GOAT 1 moved to its cold archive: only their messages come over. Open such a thread in GOAT 1 once to restore its history, delete the imported copy in GOAT 2, and import again.

The report lists anything that could not come over, by GOAT 1 thread id.

## Running it again

Importing again is safe: threads GOAT 2 already has are left alone, so a second run brings only threads that are new in GOAT 1.

## When the thread list misses threads

GOAT 2 keeps a thread index (`cards.sqlite`) next to the thread folders. When thread folders are added to `threads/` from outside GOAT 2 (a restore from a backup, a copy from another computer), GOAT 2 adds them to the list at its next start. To rebuild the whole index from the thread folders, quit GOAT 2 and run:

```
goat2 doctor --reindex-threads
```
