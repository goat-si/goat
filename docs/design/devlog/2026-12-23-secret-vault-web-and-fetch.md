# Secret Vault PR 3: web secret UX and secret.fetch

## Goal
A person who pastes a key into the composer decides what happens to it before anything is sent. A person
who is asked for a secret can see which machine and site will receive it, and how it gets there. An agent
can call an HTTPS API with a vault secret without seeing the secret.

## Baseline & Audit Evidence
Baseline `2f3c2e15df` (2026-12-23). Read in code on that date:

- The composer already isolates pasted keys in memory (`apps/web/src/composer/composerSecretIsolation.ts`,
  `composerSecretStore.ts`), and the request card already masks and auto-hides values
  (`apps/web/src/components/chat/SecretRequestCard.tsx`). This work extends both.
- Pending keys were dropped without notice when the message was sent (`useThreadComposerState.ts`, `clearAfterSend`).
- The vault stores one optional domain per secret. It has no method or path limits.
- `handoff_take_over` accepts only handoff requests, so a secret card cannot use it.

An independent plan audit found no leak and four blockers: the approval scope for `secret.fetch`, duplicate
vault entries after a retry, incomplete MCP registration, and mixed percent encoding in the scrubber. All
four changed the plan before any code was written.

## Decisions
- The detector is a character scanner without regular expressions, so its cost grows linearly with the paste.
- A message with a pending key is sent with the `[secret:NAME]` placeholder. The value stays in memory for that
  thread and is offered when the agent opens a matching card. It is never submitted automatically.
- Saving to the vault runs `create_secret` first and then answers the card. The toggle is only for
  single-value secrets, never for logins, cards or one-time codes.
- The card shows the sealed relay text only when the host reports the Pen lock as on. An older host that
  reports nothing gets a neutral line and a usable input. A route the host calls unverified locks the input.
- Receipts say a value was delivered to the machine. They say it was entered on a site only when the host
  confirms the fill.
- `secret.fetch` resolves DNS once, refuses the request if any address is not public, connects to the checked
  address, follows no redirect, and accepts placeholders only in header values.

## Proof
Added as each part lands.

## Open
- NOT RUN: every build, test and browser check for this change.
