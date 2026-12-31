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

## 2. A pasted key waits for a decision

2026-12-31, on top of `a3ccab19cadf2cb2e1f31841718e125d87f6a9a6`, which has part 1 (#8067).

**Before.** A pasted key became `[secret:NAME]` in the message, and so did any `NAME=value` line. Text such as `d=...` turned into a
secret. The agent could not use the placeholder without asking.

**Now.** Text with a key does not enter the editor. A bar above it offers four choices: save to the Vault, hold for one use, paste with
the key replaced, or paste as it is. An open card for one value adds a fifth, and Cancel forgets the paste.

- The plain text, the formatted content and a bare link are all checked, because the editor can insert any of them. A key
  that is split or hidden by characters without a width is found too, with one exception below.
- A name is refused when it is a key, holds one or gives part of the value away, since the message carries that name. Names are checked
  before anything is saved.
- While a card locks the message, the text keeps waiting. A second paste waits behind the first.
- A copied page cannot forge the chip of a saved key: its reference has to be the one that the chip shows.
- Only known key shapes count. A `NAME=value` line without one is ordinary text.
- A saved key stands in the message as `vault:NAME`, a held one as the host's own `secret-ref:` id, sent without a wrapper. Both are
  one chip. The same text typed by hand stays text.
- The waiting text and its keys live only in the memory of `composerSecretShield.ts`. They end with the editor.
- A key is saved on the machine that runs the thread, because its agent reads that Vault. Where the host cannot do that, saving is off and
  the bar says why. A thread that is about to start on another machine counts too.
- The parts that saved drafts need are in `composerSecretRef.ts`, which does not import TipTap, so the entry bundle stays without it.
- Holding is offered only for a local thread that exists. A host without it answers `not_available`, and the choice disappears.
- A held reference leaves a restored draft once its time is over, or when its end is not known.

`secretPendingKeys.ts`, the chip strip and its popover are deleted. Their placeholders have no production consumer left in the composer.

**Known limits.**

- A key that a person types by hand is not stopped before sending yet, and prompt history still keeps what was sent. Both come next.
- The viewer of a collapsed paste takes a key without a question, as before.
- The language of a pasted code block and the address behind a copied tab chip are not checked.
- A held reference inside a code block is plain text, so a restored draft drops it.
- A key saved for a new thread stays on the machine that was chosen then. The chip does not follow a later change of the machine.
  After a change in the middle of a save, all keys are saved again on the new machine, and the first copies stay where they are.
- An open cloud session offers Save too, although its agent reads no Vault. The cloud check that refuses references will cover it.
- An undecided paste is lost when the person opens another thread.
- A saved entry has no site yet, and the agent's tool for reading saved keys refuses entries without one. The site comes next.
- One paste that hides keys behind characters without a width in two different ways can keep one key readable after a choice. The fix
  comes next.
- A cloud start no longer stops for a key reference: its check looks for the old placeholder. The change needs the Rust side of the same
  golden vector and is with the lane that owns it.
- A paste while an input method is composing takes the browser's own path. Not checked in a browser.

**Proof.** The composer suite through the real editor. Breaks that made a test fail: a key that enters without a choice, a new request
id for each try, a hold for a new thread, a second save on retry, a chip that is not drawn, an expired reference that stays, the old
`NAME=value` guess, a value in the snapshot, formatted content that is not checked, a lock that is ignored, a name that is not checked, a
forged chip, a second paste that replaces the first, a split code block, a paste
that lands in the next thread, and a save to the connected host for a remote thread.

NOT RUN: a live host that holds a key, because that command is not on this base.
