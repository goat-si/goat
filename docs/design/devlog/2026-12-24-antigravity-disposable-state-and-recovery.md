# Antigravity disposable state, session recovery and count quotas

## Goal
GOAT leaves no Antigravity files behind for sessions it made for one answer, a thread whose Antigravity
history can never be accepted again continues in a fresh session, a fork from a run on another of the
person's accounts works, and quota buckets that carry counts show up in usage.

Scope: `crates/goat2-engine-acp/` (plus this entry and the `Cargo.lock` line of one workspace dependency).
`crates/goat2-host-core/src` delta: 0.

## Baseline & Audit Evidence
Baseline `origin/goat2` `e7168acd8a` (2026-12-24). All from reading code at that commit.

- Temp folder. `agents/antigravity_auth.rs:634-644` always sets `TMPDIR` (`TEMP`/`TMP`), and
  `agents/antigravity_launch.rs:53-59` takes it out again for a native program. So the leak is already closed on the
  launch path. The function itself still hands out the override, and nothing in this crate clears what older
  versions left in `antigravity-tmp/<key>` and `<profile>/antigravity-acp/tmp`.
- One-answer sessions. `engine/session.rs:99-118` writes an empty mark `goat-one-off/<id>` and asks for
  `session/delete` only when the agent advertises it. The conversation database, its side files, the `brain`
  folder and the annotations stay. A call that is dropped before `teardown` leaves no mark at all.
- The host has a storage cleanup (`goat2-host-diagnostics/src/reclaim`). It moves entries aside under
  `.goat-reclaim-*`, removes marked sessions after a day and temp entries after a week, and keeps Git checkouts, sockets,
  mounts and anything a process has open. What this lane adds must not work against it.
- Recovery. `agents/antigravity_recovery.rs:93-105` knows three classes. A history that no longer fits the context
  window, or that ends in a tool call without its result, is refused again on every resume, so the thread is stuck.
- Fork. `goat2-host-ports/src/core/fork/source.rs:172-205` compares only the driver of the source session and the
  thread's current session. After `provider.switched` between two Antigravity accounts, a fork from a run before the
  switch is Native and reaches `engine/fork.rs` with a session that only the other account's profile holds. This needs a
  finished run on the new account and a turn this host process saw. Inferred, not observed with the real CLI: the
  agent answers with an error that is not -32602, which the host reports as an unknown outcome.
- Usage. `usage_antigravity.rs:227-233` drops a bucket without `remaining_fraction`.
  `2026-12-18-antigravity-quota-reached-inline-budget.md` left a count fallback open because no recorded answer has counts.
  `ProviderUsageWindow` has no count fields, and its literals include `goat2-host-core/src`, so a new contract field
  would break the scope above.

## Decisions

### D1 Temp folder
`antigravity_environment` takes the installation's `harness_path` and sets the temp variables only when there is one.
The filter in `antigravity_launch.rs` goes away. An inherited `TMPDIR` stays as it is.

### D2 Ownership of a one-answer session
- New module `agents/antigravity_disposable.rs`. `DisposableOwner { token, opened_at }` is made before the agent starts. The
  token is a v4 UUID. Text generation names its private folder `goat2-acp-text-<token>`. The model catalog check keeps
  its fixed folder (a new folder per check would make the agent record a new project each time) and uses the token only
  in the mark.
- Two new `AcpFlavor` hooks with empty defaults: `disposable_session_opened(session, owner)` in the handshake as soon as `session/new` answered, and
  `disposable_session_ended(session, owner)` after the process has ended.
- Opened writes `goat-one-off/<id>` with `create_new` and the content `<token>\n<opened_at ms>\n`. A dropped call therefore
  leaves a mark. `session_was_one_off` no longer truncates a mark that exists.
- A caller that stops waiting kills the agent at once, and the same removal runs in the background after it has ended.
- Links above the profile are the person's own set-up: the profile path is resolved once, and everything below it has to be real.
- Ended removes files only when all of this holds, otherwise nothing is touched:
  1. the session id is a UUID and every folder on the way is a real folder (`O_NOFOLLOW`);
  2. the mark is a regular file and holds exactly this token;
  3. nobody holds `presence/<id>.lock`;
  4. every part is a regular file (`brain/<id>`: a real folder) that was created no earlier than two seconds before
     `opened_at`. A file system without creation times proves nothing, so the files stay for the host's cleanup.
- Parts: `conversations/<id>.{db,db-wal,db-shm,db-journal,meta,pb}`, `brain/<id>/`, `annotations/<id>.pbtxt`, and the mark last, so an
  interrupted removal is found again. Each part is renamed to `.goat-reclaim-<uuid>` in its own folder and then deleted. That is
  the host cleanup's name for checked entries, so it finishes what a crash leaves.

### D3 Sweeps
After a one-answer session ends, at most once a day per profile and on a blocking thread nobody waits for:
- marks with a token whose session was last used 14 or more days ago, under the rules of D2 with the token and time of the
  mark. Empty marks of older versions have no token and stay for the host's cleanup;
- native programs only: entries of `antigravity-tmp/<12 hex>` and `<profile>/antigravity-acp/tmp` last used 14 or more days
  ago. Only the instance's own folders are
  looked at, and they themselves stay, because a running program may still have them as `TMPDIR`. Kept: entries with a
  `.git`, a socket, pipe or device, another file system, more than 100,000 entries, names starting with `.goat-reclaim-`, and
  anything one of the person's processes has open or works in (`/proc` on Linux, `lsof` on macOS). When that cannot be
  told, nothing is removed. An entry is first renamed to `.goat-idle-*` and read again; it goes back if it was used in between, and only then
  gets the host's name for checked entries.
- A process that hides its files even from its owner is left out of the open files, as in the host's cleanup.
- On Linux and macOS the host's cleanup usually gets there first (one day for marked sessions, seven for temp entries). The sweep
  covers hosts whose cleanup does not run, and on Windows the marks only, since open files cannot be listed there.

### D4 Two more recovery classes
- `AbandonedToolTurn { message }` and `ContextOverflow { replay_id }`. Both restart the process and retire the session. The markers are
  whole phrases of the model APIs. Both come after signature, quota and transport, so a
  token-per-minute limit or a dropped stream never retires a session. Only the error's message and its named fields (`message`,
  `error`, `error.message`, `details`) are read, because other data can repeat what a person or a tool wrote.
- `replay_id` is the first 16 hex digits of the SHA-256 of what the person wrote and attached (`verified_authored_range`, else the
  whole input), without the context GOAT puts around it, which differs between turns, together with the thread's id. When the same message overflows again after its session was
  retired, the message itself is too long, and the text says to shorten it instead of asking to send it again.
- Hooks: `prompt_replay_id(thread, inputs)` makes the id, `replayed_prompt_message(error, replay_id)` picks the text and `prompt_retired(error, replay_id)` records the id only when
  the failed prompt settled its turn. Ids are kept in the bounded set beside the retired sessions,
  and `prompt_answered(replay_id)` forgets one whose message was answered after all.
- Standard error lines do not retire a session for these two classes, because the agent can log them and recover by
  itself. Only the fatal harness line does, which ends the process anyway, and
  not when it names a limit or a dropped stream.
- New code goes to `agents/antigravity_recovery/history.rs`, since the file is at 947 lines and the ratchet counts files over 1000.

### D5 Fork across accounts
- New module `agents/antigravity_fork_source.rs` and flavor hook `import_fork_source(session)`, called by `fork_native` after the target
  instance is known and before the agent starts, on a blocking thread.
- Nothing happens when the target profile has `conversations/<id>.db` or no other profile of this factory has it. With exactly one
  other profile that has it, `VACUUM INTO` writes a consistent copy (also while the other account's agent has the
  database open) to a private name in the target's `conversations`, mode 0600, and a hard link publishes it without replacing anything.
- The copy is removed when the fork has ended, also when the host stops waiting. A `goat-one-off/<id>` mark is written before it, so a
  crash leaves something the next fork replaces and the host's cleanup removes.
- Limits: 256 MiB with the write-ahead log, two seconds for a lock and eight for the copy, inside the host's 30 for the whole fork.
  One fork of a session per target account at a time.
- The copy gives the second account's provider the first account's history. The person asked for that fork, and a portable fork
  carries the thread's text there as well.
- Two other profiles, a link, a second fork at the same time, or a failed copy answer `Unsupported` before anything is written, and the host then
  uses its portable fork.
- `rusqlite` comes from the workspace (already in the lock file through other crates).

### D6 Counts
A bucket without `remaining_fraction` but with `remaining` (a number, or digits in a string) becomes a window. With a `limit` above zero
the used percentage is computed from both, and the label ends with "(N of M left)". Without a limit the label ends with "(N
left)", and the percentage is 100 at zero and otherwise 0, because the contract requires one. `exhausted` stays unset, as for
fractions. A fraction wins when both are there. A limit of zero means the plan has none of this quota, so that bucket stays out, as do
buckets with neither field. Negative numbers and other types count as absent.

## Plan audit (2026-12-24)
Independent, read-only, Opus 5.6 at high effort, on the first version of this plan: no P0, four P1, seven P2. The report reached
this lane cut off in its P3 list, so its closing verdict line was not seen. The four P1 changed the plan before any production code:
the temp sweep's own name for an entry being checked again, the lock, mark and clean-up owner of a fork's copy, its size and time
limits, and reading only the error's own fields. The P2 on the replay id, linked parents, dropped calls, Windows locks and a limit
of zero are folded in as well.

Kept against the audit:
- A bucket at zero without a reset time stays at 100% with `exhausted` unset. Reporting it as not exhausted would be wrong, and
  a bucket with a fraction of zero already behaves this way.
- The native fork across accounts stays, because the lane was asked for it. The risk is under Open Gaps.

## Code review (2026-12-24)
Independent, read-only, Opus 5.6 at high effort, on `0b6c97e445`. Round 1: one P1, five P2, no P0.
- P1, reproduced as a failing test and fixed: a fatal harness line that named a token-per-minute limit retired the session, because that
  path skipped the quota and transport checks.
- P2, fixed: replay ids were shared by all threads and never forgotten; a start that failed after `session/new` left no mark; the copy's
  time limit could interrupt before the statement ran; this entry lacked its results. The one on hidden processes is documented in D3.
- Round 2 on `89fc260d82`: PASS. Left open as P3: a resent message that is stopped before its answer counts as answered.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w1-l1-antigravity-state` | W1-L1 | `crates/goat2-engine-acp` | see the pull request (2026-12-24) |

## Verification Proofs
On Linux x86_64, `CARGO_BUILD_JOBS=2`, `--test-threads=2`.

- Red first, new integration tests on the old code: 6 of 7 failed (files left behind, no recovery message, "conversation not found" for the
  foreign fork). The seventh guards existing behaviour and passed. The unit tests of the new modules came with the modules and have no
  red run, nor do the count test and the environment test. The launch path had no temp override before this change either.
- `cargo test -p goat2-engine-acp --no-fail-fast`: exit 0, 1222 passed, on `df67508176`, which merges `origin/goat2`
  `f11179d7b3` (1214 before the merge).
- Load: the new integration tests and the unit tests of the three modules, 25 rounds with four test threads beside four busy loops on
  four cores: 0 failures.
- `cargo clippy -p goat2-engine-acp --all-targets -- -D warnings`: exit 0.
- `cargo check -p goat2-engine-cursor -p goat2-host-engines --tests`: exit 0.
- The checks above and below ran on `df67508176`; only this entry changed after it.
- `cargo fmt --check`, `scripts/check-layers.py --manifests`, `check:ratchets` (no cap raised, `goat2-host-core/src` untouched), `check:parity` and
  `check-discipline.ts`: exit 0.
- `scripts/disk-preflight.sh`: exit 1 for missing kache and OpenSSL headers with more than 190 GB free. The owner allowed scoped builds here.

NOT RUN:
- the real Antigravity CLI, signed in: whether it forks from a copied database, what its files look like today, and the exact wording of its
  overflow and tool-call errors;
- two real accounts;
- any compile or test on macOS or Windows. The `lsof` and Windows lock code was only read;
- the whole workspace suite and the packaged app.

## Open Gaps
1. A native fork across accounts can cost history. If the second account refuses the first one's thinking signatures, the forked session is
   retired at its first prompt, while a portable fork would have carried the text. Next step: try it with two accounts. If it fails, return
   `Unsupported` for a foreign session in `import_fork_source`.
2. No recorded `/usage` answer has counts. The field names `remaining` and `limit` come from the lane's brief. Without a limit the window
   shows 0% used, which only its label explains. Count fields in `ProviderUsageWindow` need a change outside this scope.
3. Entries the agent keeps elsewhere (its conversation summaries and project records, `presence/<id>.lock`) stay.
4. The host's cleanup does not know `<id>.meta` and removes the mark after a day, so that file stays when GOAT itself stops during a
   one-answer session.
5. Retired sessions and replay ids live in memory. After a host restart the first turn of such a thread fails once more and then recovers.
