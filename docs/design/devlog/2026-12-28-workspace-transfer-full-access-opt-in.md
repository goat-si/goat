# Google Workspace transfer blocking is opt-in in full access, and a false mark can be cleared

Issues #7644, #7530, #7514 and the second half of #7625. Base `goat2` 6fb06edf2873f2ae57e1abeab07f5c1a3479e655.

## Owner decision (2026-12-28)

In full access GOAT does not stop Google Workspace data from going to a model, another chat or another
machine. A person can turn the check on for full access too. The other modes keep it.

## Plan

1. Setting `enforceWorkspaceTransferInFullAccess`, default false, person only (Rust registry and
   `SETTINGS_ACCESS`), local windows only. Turning it on ends the runs it now refuses.
2. One question on the host, checks_workspace_transfer(thread): true unless the thread's card says
   full access and the setting is off. An unknown mode or a missing card is checked. Every place that
   refuses, withholds or skips because of a mark asks it.
   - A model gets a thread's content: the thread's own mode decides.
   - A thread reads another one (tool results, child results, waits): the reader's mode decides.
   - A thread pushes its text into another one (send, queue edit, answer, artifact comment, team
     routine): the check is skipped only when both are in full access.
   - Another machine: the mode of the thread whose text leaves decides.
3. Marks are still written in full access, so turning the check on later, or leaving full access, works
   on true records.
4. The look through an older chat follows each source only up to the time its content arrived. A tool
   call counts from the later of its run's start and its own start. A log with a clock that moved back,
   or one whose beginning is gone, is not narrowed.
5. `google_workspace.data` gets `cleared`. An owner command writes it after a fresh look finds no use in
   the chat itself and nothing that arrived. Older builds ignore the field and keep the mark.
6. A refusal carries its code, the connectors and the AI account to the model picker, the held message
   and the bot chat, with a way to App Connections and to the mark.

## What the build changed in the plan

- goat2-host-core was 355 lines over its size ratchet. The rules moved into one trait,
  WorkspaceData in crates/goat2-host-ports/src/core/workspace_data.rs, and host-core keeps the six
  functions it needs from the host. The old methods are deleted.
- The notice above the composer had no styles: the composer area is outside [data-v1]. It now draws
  in V1Boundary, and a test holds that.
- A semantic filter test in full access without a background model was still refused. Fixed.
- A full access chat whose log cannot be read can still be a source. It counts as holding every
  Workspace app. The mode is taken from the card read before, since the store drops a chat it could
  not read.

- The memory GOAT extracts by itself at the end of a run still leaves out every marked chat, in full
  access too. Every chat reads that memory and it has no mark, so words of a mail would reach a chat in
  another mode unseen. What an agent in full access writes to memory on purpose is not stopped.
- For the owner to know: a chat in full access that lists or reads a marked chat now gets its words, so
  it is marked too, and GOAT stops extracting memory from it. Before, the words were left out and the
  chat stayed unmarked.

## Review round 1 (gpt-6.1-terra, xhigh, 0bc652e703b): blocked, 4 P1 and 1 P2

- P1 fixed: an arrival in a chat without a recorded set was written before the chat had one, so a look
  that ran at the same time could drop it. A first look now comes before the arrival, as on the base.
- P1 not taken: a first look does not mark a chat for what it only read with a tool. The base look did
  not follow reads either, and a read is guessed from any chat id in a call, so following it would
  bring back false marks (#7514). Reads still count when a person reviews a mark. Reads since marks
  exist are marked when they happen.
- P1 fixed: a chat that leaves full access during a run now ends the run when it is refused.
- P1 fixed: a tool result is withheld when the reader is refused between the question and the
  arrival, or when the arrival cannot be written.
- P2 fixed: a consent saved late no longer returns to a model the person has left.

The reviewer withdrew the finding that was not taken.

Two tests of a stopped run passed without the code they were for: the fake engine ends each turn by
itself after 50 ms. They, and an older one in workspace_relay_tests.rs, now keep the turn open.

## Review round 2 (3966f899b9a): blocked, 1 P1

- P1 fixed after the round: in full access the check was asked, then the arrival was marked. A person
  who turned the check on between the two left a run going that then got the data. The host now asks
  again after the mark is written (is_free_once_marked), on every way into a chat in full access. The
  fix has a test that is red without it. No third round, by the two-round rule.

## Review of the open pull request (Opus, c227a74bca9): 2 P1

- P1 fixed: a linked machine, and a browser behind a proxy, could turn the check on and off. The fence
  beside it refused both, the new setting did not, although this entry and the pull request said that
  only the window of the computer can. Now the sending and the receiving side refuse it
  (ws/remote_settings/own_device.rs, ws_remote/remote_settings.rs). A paired phone was refused before,
  and tests hold that too.
- P1 fixed: turning the check on, leaving full access or taking a consent back did not end a turn that
  the engine had and had not reported as started, because there is no active run yet. Its start gate
  now counts as well.
- CI: the route that lists the marked chats had no wire class. It is NoStore, and a test reads the
  header on answers and refusals. It was missed because only the library tests of goat2-host-ws ran.

## Not in this change

- Connecting a Google app still needs an AI account that may have its data. That gate has no thread.
- Text that leaves for another machine carries no mark there, as before for allowed transfers.
- Live voice over linked machines still asks for consent for every Workspace app, also in full access:
  the marks and modes of the chats there are not known here.
- A reader in full access gets what it asks for from a chat in another mode, and is marked.
