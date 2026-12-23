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
- Receipts say a value was delivered to the machine. No host confirms a completed page fill yet, so none says
  that a value was entered on a page.
- When another machine asks and the connected host cannot seal the value for it, the card starts locked and the
  person has to accept that the hub can read it. A host that supported the check once and stops locks for good.
- A key pasted as a name is refused, because the agent reads names.
- The page checks a reported route against its own connection. A hub that says a value for another machine stays
  local is not believed. Any change of route, target or hub stops the send and asks again.
- The shared modules live in `packages/goat2-client/src/secrets` and the card parts in `apps/web/src/secrets`,
  because `packages/client-runtime` and `apps/web/src/components` may only shrink.
- `secret.fetch` has its own approval for the exact request, in every mode. Full access does not skip it, because
  agents do not run behind the vault fence yet. The request is cancelled when the run ends.
- Every `secret.fetch` call needs a `clientRequestId`, and the approval covers it. One id sends at most one request,
  also after a restart. The id is freed only for a refusal that comes before any connection to the site. The receipt on
  disk keeps the HTTP status and never the headers or body, because a reply can hold a new token.
- The card never shows a machine name from the host's reply. It uses the machine record of the request. When the page is
  connected to a host on another device, it uses that host's address, or its name in the account on the hosted app.
  Whether the host is on this device follows from the real connection address, not from the address of the page.
- A sealed offer (`secretIntake.offer.meta.canonicalOrigin`) for another site than the request locks the card.
- A host that refuses the status feed counts as an older host. It still locks if it supported the check before.
- `secret.fetch` resolves DNS once, refuses the request if any address is not public, connects to the checked
  address, follows no redirect, and accepts placeholders only in header values.

## Proof
- Shared client modules: 87 tests in the five `secret*` files. Linear regex check: 0 open.
- Web: composer, dock, inbox and card suites, including `SecretRequestCard.behavior.test.tsx` (route lock and
  downgrade, saved items without a value, save before answer, retry without a second copy).
- Browser: `SecretSurfaces.browser.test.tsx`, 8 checks in light and dark (one primary button, 12px text,
  no sideways overflow at 640px and 360px).
- `secret.fetch` core: 21 tests. Review of the first version found that Base64 of a longer text holding the secret
  was scrubbed at one of three alignments only, that JSON slash escapes passed, and that a cut inside a character
  failed the response. Each has a test that failed first.
- First independent review: 4 blockers, all fixed with tests. A key dropped from another window reached the draft,
  a Base64 secret could become its own public name, a send could move to another hub without asking, and the
  agent's label was the title of a GOAT notice.
- Second independent review: 2 blockers, both fixed with tests. One approval let the same request go out again and
  again, and a padded Base32 secret could become its own public name in the Add secret dialog.
- Third independent review of `b0899d566b`: no blockers. Fixed after it: a receipt that expired before its approval, the
  hosted app naming the website as the recipient, a localhost page calling a remote host local, a password left beside a
  key block, and a secret replaced while its site was being resolved.
- Known limit: `api_key=settings.api_key` stays plain text, because it looks the same as a Python argument.
- NOT RUN: `secret.fetch` against a real site. A local TLS server stands in for it.

## Open
- The connection check has run against fakes only. The host side comes from the vault transport lane.
- Allowed methods and path prefixes for `secret.fetch` are enforced when present, but the vault cannot store them yet.
