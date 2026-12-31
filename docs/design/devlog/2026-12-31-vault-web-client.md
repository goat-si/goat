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

- A key that a person types by hand is not stopped before sending yet, and prompt history still keeps what was sent. Part 3 does both.
- The viewer of a collapsed paste takes a key without a question, as before.
- The language of a pasted code block and the address behind a copied tab chip are not checked.
- A held reference inside a code block is plain text, so a restored draft drops it.
- A key saved for a new thread stays on the machine that was chosen then. The chip does not follow a later change of the machine.
  After a change in the middle of a save, all keys are saved again on the new machine, and the first copies stay where they are.
- An open cloud session offers Save too, although its agent reads no Vault. The cloud check that refuses references will cover it.
- An undecided paste is lost when the person opens another thread.
- A saved entry has no site yet, and the agent's tool for reading saved keys refuses entries without one. Part 3 asks for it.
- One paste that hides keys behind characters without a width in two different ways can keep one key readable after a choice.
  Part 3 fixes it.
- A cloud start no longer stops for a key reference: its check looks for the old placeholder. The change needs the Rust side of the same
  golden vector and is with the lane that owns it.
- A paste while an input method is composing takes the browser's own path. Not checked in a browser.

**Proof.** The composer suite through the real editor. Breaks that made a test fail: a key that enters without a choice, a new request
id for each try, a hold for a new thread, a second save on retry, a chip that is not drawn, an expired reference that stays, the old
`NAME=value` guess, a value in the snapshot, formatted content that is not checked, a lock that is ignored, a name that is not checked, a
forged chip, a second paste that replaces the first, a split code block, a paste
that lands in the next thread, and a save to the connected host for a remote thread.

NOT RUN: a live host that holds a key, because that command is not on this base.

## 3. A typed key waits before it is sent

2026-12-31, on top of part 2.

**Before.** Only pastes and drops were checked. A key typed by hand, recalled or restored from a draft went out, and the notice came
after it. Prompt history kept every sent message in browser storage, also after the host had taken the secret out of the thread.

**Now.**

- A message with a key waits in the same bar before it is sent. After a choice the key is replaced where it stands, and the message goes
  out once. Formatting around it stays. Text without a key is sent at once.
- Threads, bot chats, side chats, sending to the main thread, edits of queued messages, the agent panel, the worker answer box and an open
  cloud session go through `sendUnlessHeld` or the same check in `composerSendCheck.ts`.
- Writing on ends the wait, so typing is never blocked. A key that was let through as text is not asked about again until the person
  leaves that composer. Its value is kept in memory only.
- When the detector cannot load, or takes longer than 3 seconds, the message goes out. A message must not get stuck because of that.
  When the text changed while it loaded, nothing is sent.
- An earlier message that is edited and sent again is asked about too. That box is plain text, so it uses `useTextSecretCheck.tsx`.
- A second way to send, such as to the main thread, replaces the first one while the message waits.
- Sending to the main thread looks at that thread again after the choice. When it takes no message by then, the side chat says why.
- A private key is replaced from its first line to its END line, whatever stands before the lines, for example in a diff or a comment.
  Without an END line it goes on as long as the lines have key text.
- A saved key gets a site, prefilled when its shape names one provider. The host stores a host name or an https origin with a port.
- Names are limited to letters, digits, dots, dashes and underscores, so that `vault:NAME` ends where the name ends.
- Keys are looked for in the text as it is and without the characters that have no width. Both results are merged at their real places.
- A message with a key is not put into prompt history. When the host takes a secret out of a thread, the prompts recorded for that thread
  go, also from the global list. The thread still offers its own messages, without the secret.
- Holding is offered in bot chats too, when the bot has a local thread.

**Known limits.**

- The Submit button of a question in the dock is not checked when it is clicked. Enter is.
- Text inside a collapsed paste, line comments and browser notes that go with a message are not checked again.
- Enter asks about a key also while an upload, a model change or another send is under way. After the choice the text then stays in the
  box and has to be sent again.
- Hold once keeps a key for the side chat, also when the message then goes to the main thread. No host answers a hold yet.
- An edit that is made and undone while the detector loads does not end the wait. The text is compared again before it is sent.
- ArrowUp can still bring back a message with a key from the thread itself. Sending it asks again.

**Proof.** The composer suites through the real editor and the real history hook. Breaks that made a test fail: a message that is not held,
a second Enter that sends twice, a closed composer that sends, a forgotten choice, an edit that keeps waiting, only the raw or only the
joined text, a site that is dropped or not checked, a key in history, a scrub that is ignored or repeated, the global list left as it
was, an edited message that is not held, a key that goes out because the detector loaded late, and an older attempt that sends as well.

NOT RUN: a live host that saves, holds or scrubs.

## 4. The other text boxes, and private keys in unusual text

2026-12-31, on top of part 3.

**Before.** Three plain boxes sent a key without a question. A private key without an END line kept most of its text in the message when
something else stood between its lines, and so did one beside a certificate in columns. When a message only mentioned the BEGIN and the END
line, "Send redacted" also took away the sentences between them.

**Now.**

- A quick steer on a board, the task of a handoff to the cloud and a typed answer to a question or a decision in the Inbox use `useTextSecretCheck.tsx`, as an edited
  message does. The first line of the task is also the message of a commit that is pushed, so the question comes before the push.
- The hook asks whether the text can be sent at the click, while the bar waits and right before sending, so the bar never does what the
  button beside it cannot. The bar goes when anything changes the text.
- The name of a handoff branch is not made from a text that may hold a key.
- A board member can run on another machine than the board. A key is saved where the card of that member says it runs. Without a
  card, with two, or when only a card beside a board of another machine is known, nothing can be saved or held.
- Without an END line, up to three other lines in a row can stand between the lines of a key. Lines such as `Comment:` do not count.
- A key ends at the END line of a private key. A certificate beside it does not end it.
- Words between a mentioned BEGIN and END line stay only when all of them are plain words. A digit, a capital inside a word, or one of
  `+`, `/` and `=` is enough to replace them, because a key can be written in short groups. In such groups and without an END line a
  key can stay.

**Known limits.**

- Without an END line, a last line of fewer than 16 characters can stay, and so can key text after more than three other lines or beside
  a certificate with more text on its line.
- Without an END line, a long path or hash soon after a mentioned BEGIN line is replaced too.
- A private key saved from a diff or a comment keeps the marks before its lines, so it does not work as a key.
- Two private keys of different length side by side: the longer one can keep lines.
- The shared rule for whole private keys takes very long for a BEGIN line with some thirty short `Comment:` lines and no END line.
  It is older than this work and belongs to the redaction package.
- A BEGIN line with unusual spaces is not found. The shared rule looks for ordinary ones.
- A cloud agent reads no Vault, but the handoff offers Save, as an open cloud session does.

- Other boxes with text that an agent reads later, such as the instructions of a bot or the prompt of a routine, are not checked.

**Proof.** One test for each box through the real component, and the shapes above in the detector suite.

NOT RUN: a real push of a handoff.
