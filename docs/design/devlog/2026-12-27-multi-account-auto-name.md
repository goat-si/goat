# Adding an account without a name, and names that fill themselves in

## Goal
A person adds a second account of a provider by pressing one button. No name is asked for. Once the account is signed in, every
screen shows the account it really is. A name the person typed always wins, and typing one stays optional.

## Baseline & Audit Evidence
Baseline `07156248130` (`goat2`), read 2026-12-27.

- Observed: `apps/web/src/providers/AddAccountModal.tsx` keeps Continue disabled until a name is typed. Ids are already `codex-2`, `codex-3`.
- Observed: iOS `SettingsAddProviderAccountModel.save` stops with "Enter a name for this account." and makes ids from the name (`codex_work`).
- Observed: Android `ProviderAccountsController.save` returns when the name is empty, and the dialog disables its button.
- Observed: `goat2 provider add` needs `--alias`. `provider.add` (MCP) needs `instanceId`, its `displayName` is already optional.
- Observed: the host stores and sends one `displayName`, and accepts an instance without one.
- Observed: `isAdded` (`apps/web/src/providers/view.ts`) lists a switched-off account only when it has a name, so an unnamed one would vanish.
- Observed: account labels on the wire are masked addresses by contract (`ProviderWireUsage.accountLabel`).

## Decisions
1. **The automatic name is its own field.** `ServerProviderEntry.accountName` is computed by the machine that owns the account and never stored.
   `displayName` stays the person's own name. Clients send `displayName` back when they switch an account on or off, so an automatic name put
   there would turn into a typed one and go stale after the next sign-in.
2. **One order everywhere:** `displayName`, then `accountName`, then the slot ("Account 2", "Codex 2").
3. **What the name is.** The signed-in address, masked as everywhere else (`j•••@example.com`), else the organization or plan label, else the plan.
   Never a token, a key, an endpoint or an account id. Two accounts of a provider that would read the same get their id added.
   Providers send these texts, so a name is taken only when every word reads like one. Links, machine names, addresses that
   cannot be masked, keys and long ids give no name, and the slot is shown.
4. **When it is there.** Only while the account is signed in and the provider has more than one account. A provider with one account keeps
   reading "Codex" (PHIL-02, default is silent). Registry agents are separate programs and never get one.
5. **Ids** are the next free `<driver>-<n>`, from 2, compared without letter case, whether or not a name was typed. This replaces the ids iOS made from names.
6. **An empty name is sent as no `displayName` at all**, never as an empty string or a made-up one.
7. **Clearing a name** in an edit form brings the automatic one back.

8. **A new account is only ever added.** `set_provider_instance` takes `createOnly`. The host then refuses an id that is taken, in any letter
   case, as `conflict` / `instance_exists`, under its writer lock. Every client goes on to the next id, at most 16 times. Before this, two
   windows that picked the same id from the same list wrote over each other. An older host ignores the field and behaves as before.
9. **Ownership is asked, never guessed.** After a lost answer a client sends the same request with the same request id. The host repeats its first
   answer, so ok means "yours" and `instance_exists` means "someone else's". Clients no longer compare id, name and sign-in state.
10. **The name is there the moment the sign-in succeeds.** While the row is still being checked, the host names it by the sign-in it just accepted,
    and forgets that sign-in as soon as a check says something else.

## Slices
| Slice | Files |
|---|---|
| Host, CLI, MCP | `goat2-contracts`, `goat2-host-engines`, `goat2-host-ws`, `goat2-host-cli`, `goat2-host-mcp-dispatch`, catalog |
| Web, desktop | `apps/web/src/providers`, `packages/goat2-client`, `packages/shared`, `packages/contracts`, nine languages |
| iOS | `apps/mobile-ios` |
| Android | `apps/mobile-android` |

## Reviews
- Round 1 on `30d8bcb3ab`: 0 P0, 3 P1 (ids picked from an old list, unsafe labels, adoption by guessing). Round 2 on `7a8d630f25`: 0 P0, the same three P1
  still open in part, and one P2 (a signed-out account could get its name back). Decisions 3, 8, 9 and 10 answer them.
- Closing check on `104d509141`: 0 P0, 2 P1, id collisions closed. (1) A dialog closed before a late answer could delete an account another window
  had made in the same slot since. The deletion was there before this lane. It now leaves an account alone where a sign-in runs or is done
  (test first seen failing). (2) A key without digits, sent by a provider as its plan, would pass as a name. Not changed: the same text is
  already in the same frame as `auth.label` and on the account card, unfiltered, so the name shows nothing that was not shown.

## Verification Proofs
Run on macOS on the code of this entry's commit unless a commit is named.

| Check | Result |
|---|---|
| `cargo test -p goat2-host-engines --lib providers::` | 434 passed |
| `cargo test -p goat2-host` account, CLI, MCP, lock and remote settings suites (5) | 49 passed |
| `cargo test -p goat2-contracts`, generated files | passed |
| Web unit tests (providers, host, onboarding, settings) | 2940 passed, providers again after the last fix: 502 passed |
| `e2e/multi-account.spec.ts`, Chrome | 18 passed |
| iOS account suites (4), `xcodebuild test` | 36 passed |
| Android account suites (4), `assemblePreviewDebug` | 55 passed, built |
| `pnpm -r typecheck`, `check:i18n`, `check:parity`, `check:ratchets`, `check-discipline` | passed, 0 findings |

Failed before the fix: `provider add --login` answered without the account's name (Linux, `f0e9e025c1`). The iOS tests for a taken id, a lost
answer and `createOnly` (4 tests), and the Android ones for `createOnly` and the repeated request (3 tests).

## Open Gaps
- `goat2 provider add` and `provider.add` (MCP) add the account and leave the sign-in to `--login` and `provider.login`. The apps start it at once.
- The host forgets its answers when it restarts. An add repeated after that is told the id is taken and makes a second account, unsigned and
  removable.
- An add whose answer stays lost, and whose name is then changed, can leave an account nobody signed in to. It is listed and can be removed.
- The Android bridge hands over the code of a refusal without its reason. Android reads `conflict` on a create as "id taken".
- NOT RUN: `swift test` (not allowed on this Mac), a phone or emulator paired to a live host, a real provider sign-in, Windows.
- NOT RUN to a green end: the whole web suite (load timeouts in two suites, both pass alone on base and head) and the whole Android suite
  (`r19C_exhaustiveHostFrameRouterAndZeroParseFastSkip` expects 91 frame types and gets 92; neither side of it is changed here).
