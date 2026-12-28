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

## On a host that keeps account settings (stage 2, on PR 2 head `a1709f82b4`)

PR 2 was merged into this branch, because pushed branches are not rebased here (AGENTS.md).

- **Capability:** `host_status.multiAccountSettings` decides. Without it everything above works as before. With it,
  `hostAccounts.ts` reads the default, order, pauses and rules from the settings feed, where a missing field means the default.
- **Edits:** default, order, pause and rename go out one entry at a time (`patch_provider_accounts`), in the order they were
  clicked. They show at once and go back with the reason when refused. A pause leaves the account on and signed in.
- **Another machine:** the picker, the composer mark and the limit bar read that machine's settings and change them there. A
  machine that answers `remote_outdated` falls back to the older way and hides the rules.
- **Order:** the default comes first, as in the host's own search. API key accounts the host passes over come last. That is
  every one that is not the chosen default while keys are left out, and the built-in one too once a subscription is signed in. Moving an account into the first place makes it the
  default. A paused account and an API key account cannot get there.
- **An account nobody picked:** a new chat names its account, so the host's rules for unnamed work do not protect it.
  `newChatAccount.ts` applies them for new chats and for new bots on another machine. The first provider that can take work
  decides, the remembered one before the others. In it the first account with room is used, in the host's order. At a limit
  the limited account stays selected and shows the limit bar. Only with automatic switching on is it passed over for another
  account of the same provider. An account that would spend credits is never selected. An API key is used only as its
  provider's chosen default, or by a person without a plan at any provider. Otherwise the chat asks for a model. A paid or
  credit-spending account taken in one thread is not remembered for new chats. Until this machine's settings and status have
  arrived, the remembered account stays and shows no number.
- **Rules:** the notes say what the host does today. Automatic switching covers only work that names no account. The host
  leaves it out of its settings while it is on, so an absent value reads as on. With extra
  credits off, a thread already on the account can still spend them, because the host refuses an account by name only when it
  is paused or the provider closed its sign-in. The picker does not offer those (PR 2 `9578ffb01b`).
  `runningSessionSwitchPolicy` is saved and has no effect yet, and its note says so. `claudeOAuthUsageChecks` has no row: the
  Claude check asks Claude Code for the limits (`get_usage` in `goat2-engine-claude/src/probe.rs`) whatever the setting says, so
  a "passive only" switch would be untrue. The row can come back once the host reads the setting.
- **Health:** cards give the reason, the end of the limit and the appeal link. The picker shows a word in place of the
  percentage. The list is not sent again when a limit ends, so a stated end that has passed counts as over.
- **Repeated sign-in:** the dialog names the account that has it and starts a new sign-in in the same slot.
- **Limit bar:** an API key account is offered as "Continue with paid API", never as the next account.
- **New chats** on this machine start on the default account. The last-used model also remembered an account picked for one
  thread, which moved the next new chat too. A chat never moves to an account that is limited, spends credits, or is billed
  per use without being the chosen default. An account whose check still runs may be such a one. The default model chosen at setup keeps its account.
- No command redeems a reset credit yet, so the bar has no button for it. Cards show how many are left.

- **Review of `4e27e88607`** (independent): no P0, four P1, four P2, three P3. The two that could spend money came from the new
  chat rule above. All are fixed, except that a new chat on another machine still waits for the person to pick a model there.
- **Second review, of `290390c455`:** ready, the four P1 fixed, no new P0 or P1. Its four P3 (a finished add dialog that went
  stale, two places for an API key account in the order, focus after resuming a single account) are fixed after it with tests.
  NOT RUN: a review of those four small fixes.
- `seamContracts.test.ts` failed since PR 1 split `phone_policy.rs` again. PR 2 fixed its reader in `f2a9fa8903`.
- **First-frame size:** CI found the thread start with a terminal drawer 7.4 KB over its 2,960,000 B gzip budget (PR 2 had
  2.0 KB left). The budget stays. Strings that only on-demand screens name moved to lazy groups (`providers`, `botFace`,
  `automations`), the limit bar loads on its own (`deferredRateLimitRecovery.ts`), and the chip and new chats read the default
  through the small `accountView.ts`. Now 2,959,212 B. `node apps/web/scripts/check-entry-bundle.mjs` is not part of the local
  gates listed above, so run it too.
- `ci.yml` runs only for pull requests into `goat2` or `main`. A stacked one gets no web jobs from `ci:web`, so they were
  started with `gh workflow run ci.yml --ref <branch> -f lane=web`.
- That lane also found that the limit bar's render function changed with every render, so the banners rendered again for each
  streamed word and typed letter (`timelineStreamingRenders.browser.test.tsx`). It now takes one computed value.

## Delete on every added account's card (2026-12-28)

- Reported by the owner: a paused or signed-out account's card held Resume alone. Delete was only in the sign-out dialog and in
  the header of the account's own page. iOS and Android already had it on every added account.
- Baseline `1f3037478a`. The card now has Delete for every account but the built-in one, in every state. It asks the same
  question as the header button, and both share one function (`ProviderDetail.tsx` `deleteInstance`).
- An account without a name is asked about by its number ("Codex · Account 3"). The header used to say "Delete Codex?".
- The question comes before the page turns busy. A busy page disables the pressed button, and Cancel could not give it the focus back.
- After a deletion the focus goes to the next card, else the one before, else the heading. A deleted account's own page hands over to
  the provider's next account and its heading takes the focus (`providerFocus.ts`). The sign-out dialog's Delete ends the same way.
- Review of `b61d4d523a` (gpt-6.1-terra, xhigh): no P0, two P1, both fixed with tests seen failing first. An account that another
  window replaced or removed while the question was open is asked about again or left alone. A pending focus move stays on its machine.
- Proof: `ProviderAccounts.test.tsx` and `ProvidersMode.groups.test.tsx` (10 tests, all seen failing first), and five tests in
  `e2e/multi-account.spec.ts` in Chromium, Light and Dark, 1440 and 390 px.
- Two older tests in that spec ("Settings lists a provider once") expect 9 provider rows and get 8, on the baseline too.
- NOT RUN: packaged desktop app, a live host.

## Known limits

- Closing the window or leaving the page during a sign-in leaves the unfinished account in the list.
- When the dialog is closed and the add request never gets an answer, an account that appears only after the request gave up
  stays in the list.
- OpenAI's terms prohibit getting around usage limits, and a search summary of Anthropic's policy describes a similar
  restriction (checked 2026-12-23). Owner decisions 2026-12-23: keep the next-account button and the automatic switch, and
  have the switch on by default (PR 1). Its note says so, carries the terms notice and says to turn it off where they forbid it. Choosing an account per thread stays the main way.
- The client cannot tell whether another machine is too old for the rules until that machine answers an edit, so they can show
  for an older one. Its refusal is shown and the change goes back. Until then its accounts show in the built-in order.
- New bots still start on the first ready account, not on the default one.

## Proof

- Component tests: `ProviderGlyph.accounts`, `accounts`, `ModelPicker.accounts`, `ProviderAccounts`, `HostAccounts` in `apps/web/src/providers/`.
- Browser: `apps/web/e2e/multi-account.spec.ts`, Light and Dark, plus Korean at 768px.
- Independent review of `2341dd556c5`: no P0, three P1, all fixed with tests.
- Second review, of `f09126c575d`: the three P1 are fixed, two new P1 and two P2. A late clean-up could delete a newer
  account with the same id, a paused built-in account could not be turned on again, a refused add could take over an account
  from another window, and a limit switch was lost while Persistent locks the model. All four are fixed. The first three have
  tests that fail on the old code; the fourth has a test of the banner only.
- NOT RUN: a third review of those four fixes (AGENTS.md allows two rounds).
- `providers`, `composer-effort`, `model-picker-signin-jump`, `no-provider-picker` and `settings-projects` specs: 34 of 60 fail on
  the base commit, and the same 34 fail here.
- Third review, asked for by origin, of `60bdf2e386` (everything after `290390c455`): one P1, four P2 and one P3, all fixed. With
  the default account closed or paused, a new chat could start on an API key account. `newChatAccount.test.tsx` covers each
  finding, and ten mutations of the new rules are each caught.
- Second round, of `b41b127f20`: within one provider the P1 was fixed, but a chat could still move from a plan to another
  provider's API key. One P1, one P2 and five P3, all fixed with tests. NOT RUN: a third round (AGENTS.md allows two).
- NOT RUN: packaged desktop app, a live provider sign-in, a second real machine.
