# Settings > Providers: one row per provider

Branch `feat/web-providers-sidebar-group-multi-account`, started from `origin/goat2` `2634dfb309`. Scope: `apps/web`.

## Goal

The provider list on the left shows each provider once. Its accounts are viewed, switched, renamed and ordered in the
account cards on the right, which already did all of that.

## Baseline

Observed at `2634dfb309`: `ProvidersSidebar` (`apps/web/src/providers/ProvidersMode.tsx`) drew one row per provider
instance, so a second Codex account repeated the provider, with a grip of its own.

## Decisions

- `apps/web/src/providers/providerGroups.ts` groups with `accountGroupKey`, the rule `accountsOf` uses. A registry or custom
  ACP agent stays a row of its own.
- A group has two lists. `members` are the accounts with a card on the right (`accountsOf` with `withBuiltIn`); they decide
  which row an account marks and move with it. `accounts` are the ones the person added; they decide the name, the number,
  the state and the search. A removed account is not counted, and its card still opens.
- State: ready while any account that is on is ready, otherwise what the first account that needs something says, and
  "Paused" when all are paused or off. A provider with one account keeps the line it had.
- Reorder saves `providerOrder` with all accounts of a provider next to each other. Inside the block they keep the saved
  order, because on a host without account settings that order numbers them and names the default.
- The open account is kept while the address stays the same (`openAccount`): switching it off, changing the default or a
  host list that arrives before the command's answer does not move the page. A deleted or removed account hands over to
  the same provider's next account.
- The number of accounts never shrinks; a long state is cut first.

## Audit

Plan audit (Claude Opus 5.6, high): round 1 found one P1 (a removed account stayed in the count), round 2 two P1s in the
rules for the open account (narrow layout, a list that arrives before the answer). All were folded into the plan before
the code, and a third pass reported 0 P0 and 0 P1.

## Code review

Claude Opus 5.6, high: 0 P0, 0 P1. Fixed from it, red first: the landing account waits until the host has said whether it keeps
account settings, and Remove picks the next account from the list as it is when the host answers. Added: a remote reorder
test. Kept on purpose: an account switched off from another window stays open as Off until the person leaves its page.

## Mobile (read only, inferred from code)

- iOS `SettingsProviderAccountsPage.swift` lists one entry per account inside each machine's section.
- Android `SettingsProviderAccountsScreen.kt` does the same (`providers.forEachIndexed`).

Neither groups by provider. Not changed here.

## Open

- After Remove or Delete the keyboard focus falls to the page, as before this change.
- 36 tests in `providers.spec.ts` and `settings-list-detail.spec.ts` fail the same way on `2634dfb309`. They are outside
  fast CI and were not repaired here.
