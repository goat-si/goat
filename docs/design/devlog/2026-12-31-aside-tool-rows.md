# Aside tool rows: results, garbage tools, labels, images

## Goal
Tool calls of a local Aside turn read like those of other agents: each result under its own call, no invented
tools, real arguments, GOAT calls recognised, images shown where that is safe.

## Source decision (2026-12-31, CLI 2.26.1224.1830)
No official, documented, structured live source exists for a local turn. `exec --json` and `session resume --json`
print one object at the end. The `exec` tool of `aside mcp` declares no steps and takes no model, effort or
permission. Remote Control needs a plan, a sign-in and a relay, and stays as it is. So the bridge keeps reading stderr.

## What the CLI prints (own recordings, nine turns, two models)
- A call is an empty line and `name(key: value, ...) [id]`. Values are JavaScript literals. Long strings are joined
  with `+`, and further lines are indented. Only the first call of a turn has no id. After a message sent into a
  running turn, the next call had one.
- A result is an empty line and ` > text`, written at once. It names no call, and its further lines have no mark.
- All calls of a step are printed before its results, and the results in the order of their calls. A call that printed
  nothing has no result at all.
- A thought starts with `Thinking: ` on the line after a result, without an empty line. It arrives in pieces and may
  hold empty lines.
- Consecutive calls start less than 5 ms apart (one step, 269 pairs) or more than a second apart (the next step,
  15 pairs), with nothing between.

## Decisions
1. A line can end a result only after a pause of 100 ms or where a write surely starts. Other output starts no tool,
   thought, error or session.
2. A write surely starts at the start of a read, when the read before it ended with a line and cannot have filled the
   pipe. macOS tells the size of a pipe: of 20,233 reads, the 11,841 that ended inside a write had just that size, and
   no other one had. A multiple of 512 bytes counts as full too. Elsewhere 8 KiB do.
3. Results go to the calls by order when as many surely start as there are calls, and none is a text that only another
   tool prints. A line that only looks like a start is text of the result before it.
4. The owner is in doubt when an output holds a complete call with an id after an empty line: a late reader may have
   taken the next call together with the result. So is what follows a finished result.
5. No output is lost. What has no certain owner is shown in one neutral row that names the calls, and those end without a
   result. A cut output says how much is missing, and each result has room of its own. A neutral row holds about 256 KiB.
6. A later call without an id is prose inside a thought. Elsewhere it means that the format changed: the rest of the
   turn is shown neutrally, and that is logged once. A turn that got a message meanwhile may hold such a call.
7. The first session line counts, and only before the first call. A later one is ignored and logged without its value.
8. A thread reads stderr, because writes follow each other after as little as 5 microseconds. It sleeps in the read
   itself, which wakes up faster than a wait before it, takes what comes and only then wakes up the parser. The queue
   between them is bounded.
9. The bridge holds the pipe of stderr too and writes a random end mark once the CLI exited. The reader looks for it
   anywhere, also split over two reads, keeps what stands before it and drops what follows. So a process that keeps the
   output open, or even writes on, does not keep the turn open. The answer text ends after one quiet second or 1 MiB,
   the most an ordinary process can give a pipe on Linux, and 10 seconds after the exit nothing is read any more.
10. A line that starts like a call but cannot be read is shown as a call with its raw text, and its step is in doubt.
11. A resumed turn starts with the session it resumes. The first session line before the first call replaces it, unless
    it stands in a thought. The CLI, 2.26.1224.1830, does not do that for a session that is gone: for an unknown id and
    for a deleted one it printed "Error: Session not found" and ended with exit code 1.

## Known limits
- Parallel rows close together, when the last result is in or at the next step. GOAT writes a row once, so a result is
  not shown before its owner is certain.
- Neutral are steps in which one call printed nothing, in which an output holds what looks like a call, or in which
  two writes still ended up in one read.
- Two parallel calls a second or more apart would be taken for two steps. The CLI prints the calls of a step in one go:
  269 pairs were less than 5 ms apart, and the next step came after 1.28 s or more.
- What a process that the CLI left behind writes before the end mark is shown, and so is what it writes to stdout until
  the reading ends. When it writes to stdout slowly and without a pause, the turn ends up to 10 seconds late.
- A notice such as "retry(in: 5s" before the first call becomes a call row and makes the results neutral.
- A thought line such as "main(argc) is fine" right before the first call makes that step neutral.
- A thought line written exactly like a call becomes a row.
- If a full pipe were not known as one, a wrong owner needs three more things at once: the read ends exactly before an
  empty line, " > " follows in the same output, and another call of the step has no certain start.

## Verification
- Two turns recorded together with the CLI's own event log, which names the owner of each result (32 calls, two models,
  prompts made of difficult cases). The first finished update of a row counts.

  | bridge | right | neutral | wrong | never finished | invented tools |
  |---|---|---|---|---|---|
  | before | 0 | 0 | 12 | 20 | 10 |
  | after | 20 | 12 | 0 | 0 | 0 |

  Of the 12 neutral calls, 6 stand beside a call that printed nothing and 6 beside an output with a complete call.
- Ordinary turns, seven reads and commands at once: 105 of 105 calls right in five real turns. An earlier build, whose
  reader woke up more slowly, had 77 right and 28 neutral, and one that shared a task with the parser 10 and 9 of 19.
- Replay with random read borders, 76,931 calls, half of them difficult: none wrong, none lost, none invented.
- A fake CLI with known owners and a bridge stopped for up to 400 ms, 1,076 calls: up to 20 at once, empty results, results
  up to 260 KiB, outputs that imitate results also where a pipe is full. None wrong, none invented. An earlier build
  without the check for the start of a write had 76 wrong, one without the rule for full pipes 8.
- Late bursts, text after a finished result, 5,000 calls with 17 KB each and 30,000 lines that could end a call: no
  output lost, none under a wrong call, and no turn delayed.
- A process left behind that writes to stderr or stdout with gaps of 0 to 10 ms, after an exit and after a cancel: 0 of
  180 turns hung. Before, 6 of 8 hung when it wrote to stderr without a pause.
- After the changes of the review the event log, the replay (76,931 calls) and the late bursts were run again: none
  wrong, none lost, none invented. The fake CLI with known owners ran with 10,512 calls, none wrong. No new real turns.
- `cargo test --locked -p goat2-aside-acp` and clippy with `-D warnings`: exit 0.

NOT RUN: Windows, a newer CLI.

## Labels and GOAT calls (second change)
1. Arguments become real fields, such as `command`, `path` and `query`. Text that does not parse stays raw, and the raw
   text of a `bash` call is its command, so that a command is always shown.
2. Aside picks the arguments and titles of its calls, and its settings name its MCP servers. The host, the store and the
   clients read the name and the input of a finished row again to see whose call it is. So the row itself holds nothing
   to read that from (`items/plain_call.rs`): a fixed list of Aside's own tools keeps their names, and any other name is put
   in "aside(...)", such as "aside(goat2.goat_call)". Some clients read only the end of a name, others the start. A person
   reads "goat2 · goat_call". Titles lose control and direction characters, and the title of a `repl` call stands behind
   "Repl: ", so that nobody takes the agent's words for GOAT's.
   Arguments outside a fixed list stand as text under "arguments". For `bash` that is every one except the command and the
   title, in a comment after the command and an empty line. Hidden characters in a command and in code are written out, such
   as "\u{202e}". The call that approvals read keeps them. Secrets are taken out of the title, the arguments and the code, as
   from every output. The command is shown as for other agents, which is without that.
3. Only the host makes such a row GOAT's. It already checks the `goatTurn` of each such call and now keeps the length and
   the hash of the answer it gave until the run ends. A finished row becomes a GOAT row only when it shows that answer to
   the same tool in the same run. Each answer counts once, one under 32 bytes never, and equal answers to calls of
   different paths name neither.
4. This changes how a row reads. Approvals, grants and auto-allow read the call itself and are the same or
   stricter: a call whose arguments name one of GOAT's own tools can be refused where the person was asked before.
5. A file counts as changed only when the CLI says so for this very file: "Successfully wrote '<path>'", "Successfully
   replaced N block(s) in <path>." with the number of its edits, or "Successfully appended to <path>." Everything
   else is a plain row with the arguments and the result. So is a change whose text was cut, since its number of lines would be
   wrong.

Seen with the real CLI: "EACCES: permission denied, open '<path>'", "Error: edits[0].old_string not found in <path>",
"Error: file already exists at '<path>'. cannot overwrite", "Error: file not found: <path>", "[exit code 3]" and "Error:
Error: test error". All of them stay in the row. `webfetch` and `websearch` errors were not provoked.

Limits:
- A GOAT call reads as a call to the other server until it finishes. It stays one when its result was in doubt, its answer was
  short or GOAT refused its `goatTurn`. Aside cuts an output near 16,000 characters and GOAT answers up to 32 KiB, so a long
  answer is not recognised either. The code of such a call stays visible, as for every other server.
- The title of a `bash` call is not shown.
- A failed call has no mark of its own, only its text. The row of `websearch` and `webfetch` shows the query or the address and
  the links of the result, but not an error or a list of queries.
- The line count of a change can be too low: empty last lines are not counted, a new file always reads as one without a line end
  at its end, and several edits at once are counted as one text.

Verification: a recorded turn replayed through throwaway hosts before and after, with its code mode call run on that
host. Before: "Ran bash", ".get", "Mcp__goat2__goat_run". After: the commands and "Ran code mode, 2 calls (docs.search)".

NOT RUN for the second change: Windows, Linux, `cargo test --workspace`. On macOS ten `stdio_pool` teardown
tests of `goat2-host-mcp` fail with and without these changes.

An approval question that the client never answers keeps the bridge from ending when its input closes. This is older than
these changes and was seen in a Remote Control test, whose client now answers it.
