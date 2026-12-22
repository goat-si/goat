# Multi-account PR 3, stage 1: web and desktop UI

Branch `feat/multi-account-3-web-ui`, based on `goat2` at `0d6a765007c`. PR 1 (detection core) and PR 2 (MCP, CLI, remote)
are separate branches. This stage works on a host without them.

## What works on today's host

- **Accounts** are the instances of one driver (`codex`, `codex-2`). `apps/web/src/providers/accounts.ts` numbers them in the
  host setting `providerOrder`; the first account that is on is the default. Set default and the up and down buttons save
  that setting, for this machine or the one chosen in Settings.
- **Logo:** the default account keeps the plain mark. Account 2 and up cuts its number out of the mark with an SVG mask.
- **Model picker:** one rail icon per driver, a switcher in the list header, Set default in one click, and a 28px bar under
  the footer while the thread runs on another account. The panel stays 420 by 360. A running turn finishes first, and the
  waiting notice names the account.
- **Settings > Providers:** account cards with rename, Pause, order, limits and a sign-out for that account only. Changes
  show at once and go back with the reason when the host refuses.
- **Add account:** the host needs an instance before a sign-in can start, so one exists while the dialog is open. Cancel and
  Escape delete it again. An account the host reports as a repeat is not kept. One that only has the same address and plan
  can be another workspace, so the person decides.
- **Rate limit:** the thread banner offers the next account with room, another model, or waiting. While a turn runs, the
  switch waits for the next one. Accounts billed per use are never offered.
- `ProviderDetail.tsx` went from 999 lines to about 300 by moving whole sections into their own files.

## Waiting for PR 1 and PR 2

- `AccountPolicyRows.tsx` has the five policy rows with the PR 1 names. Nothing mounts them yet.
- The rate-limit bar takes a paid choice (reset credit or paid API). Nothing passes one yet.
- Credits, reset credits and `accountHealth` are read when the host sends them.
- PR 1 leaves out settings at their default, so a missing field does not tell an older host from a default one. PR 2 adds the
  protocol capability `multi_account_settings/1`. The policy rows show only on a host with it, and a missing field then means
  the default.
- `driverDefaultAccounts`, `providerAccountOrder` and `pausedAccounts` replace `providerOrder` and `enabled` in `accounts.ts`
  and `ProviderDetail.tsx`.

## Known limits

- Closing the window or leaving the page during a sign-in leaves the unfinished account in the list.
- When the dialog is closed and the add request never gets an answer, an account that appears only after the request gave up
  stays in the list.
- OpenAI's terms prohibit getting around usage limits, and a search summary of Anthropic's policy describes a similar
  restriction (checked 2026-12-23). Owner decision 2026-12-23: keep the next-account button and the automatic switch. The
  switch is off by default and carries the terms notice. Choosing an account per thread stays the main way.
- Another machine's accounts show in their built-in order in the model picker and have no Set default there. Settings has it.

## Proof

- Component tests: `ProviderGlyph.accounts`, `accounts`, `ModelPicker.accounts`, `ProviderAccounts` in `apps/web/src/providers/`.
- Browser: `apps/web/e2e/multi-account.spec.ts`, Light and Dark, plus Korean at 768px.
- Independent review of `2341dd556c5`: no P0, three P1, all fixed with tests.
- Second review, of `f09126c575d`: the three P1 are fixed, two new P1 and two P2. A late clean-up could delete a newer
  account with the same id, a paused built-in account could not be turned on again, a refused add could take over an account
  from another window, and a limit switch was lost while Persistent locks the model. All four are fixed. The first three have
  tests that fail on the old code; the fourth has a test of the banner only.
- NOT RUN: a third review of those four fixes (AGENTS.md allows two rounds).
- `providers`, `composer-effort`, `model-picker-signin-jump`, `no-provider-picker` and `settings-projects` specs: 34 of 60 fail on
  the base commit, and the same 34 fail here.
- NOT RUN: packaged desktop app, a live provider sign-in, a second real machine.
