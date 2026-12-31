# Vault and sign-in help in the web client

2026-12-31, started from `c848569e7cc9d16137daf725c993d64546892985`.

## 1. A thread is read again after a secret was taken out of it

**Before.** The client ignored `secret.scrubbed`. An open window kept showing the old text, and so did the copy in the local cache.

**Now.** `packages/goat2-client/src/hostStoreVault.ts` drops every held line of the thread and subscribes again without a cursor.
The next save of the cache then replaces the copy on disk.

- Each view remembers how far the host's log went when its lines were read (`readThroughSeq`). Only a newer `secret.scrubbed` starts
  a reread, so the same line in the new replay does not start another one.
- A thread from the cache counts as read up to its cursor. Lines without a cursor are dropped when the thread is subscribed again:
  the host then sends only a recent tail, which may not reach back to the change. An unreachable machine's thread that never
  finished loading therefore shows no lines until the machine answers.
- This holds for a live line, a batch, a page, a history backfill and a thread restored from the cache.
- The whole view is read again, because queued inputs, checkpoints and folded turns can hold the same text as the named lines.

**Known limits.** A thread that is not open hears of the change only when it is opened, so its cached copy stays until then. The
prompt history of the composer still keeps what was sent. A bot thread whose lines were dropped for want of a cursor keeps its
remembered results in memory, where they are only compared and never shown or saved. A fork does not hear of a change in its parent. Pages of older history
have to be loaded again. An agent cursor that hides during the reread can stay until its next update. The native clients do not
handle the event yet. No host sends the event at the commit above. The host has to finish the rewrite before it appends the event.

**Proof.** The suite of `@goat2/client`. Each of these deliberate breaks made a test fail: no stop condition, the old subscription id,
no marker from the cached cursor, lines kept without a cursor, a lost machine, bot results that were kept, an ignored backfill, an ignored page, and tool output
that was kept.

NOT RUN: a live host that removes a secret, because none does yet. Rust checks, because no Rust file changed.
