# Google Workspace transfer blocking is opt-in in full access, and a false mark can be cleared

Issues #7644, #7530, #7514 and the second half of #7625. Base `goat2` 6fb06edf2873f2ae57e1abeab07f5c1a3479e655.

## Owner decision (2026-12-28)

In full access GOAT does not stop Google Workspace data from going to a model, another chat or another
machine. A person can turn the check on for full access too. The other modes keep it.

## Plan

1. Setting `enforceWorkspaceTransferInFullAccess`, default false, person only (Rust registry and
   `SETTINGS_ACCESS`), local windows only. Turning it on ends the runs it now refuses.
2. One question on the host, `workspace_transfer_enforced(thread)`: true unless the thread's card says
   full access and the setting is off. An unknown mode or a missing card is enforced. Every place that
   refuses, withholds or skips because of a mark asks it.
   - A model gets a thread's content: the thread's own mode decides.
   - A thread reads another one (tool results, child results, waits): the reader's mode decides.
   - A thread pushes its text into another one (send, queue edit, answer, artifact comment): the check
     is skipped only when both are in full access.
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

## Not in this change

- Connecting a Google app still needs an AI account that may have its data. That gate has no thread.
- Text that leaves for another machine carries no mark there, as before for allowed transfers.
