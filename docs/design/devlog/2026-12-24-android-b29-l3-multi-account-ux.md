# Android Beta .29: several accounts of one provider

Branch `goat2_android_b29_l3_multi_account_ux`, based on `goat2` at 90432ec904. No pull request: the Beta .29 integration takes the branch.

## Goal
A second account of a provider, such as a Codex account named "work", showed a generic chip icon in the model picker and could not be told apart
from the first. The phone now shows accounts the way the desktop app does.

## What changed

| Where | Now |
|---|---|
| Providers frame (`LiveGoatCoreClientUsageAndCatalog.kt`) | Each `ComposerModelOption` carries its driver, colour, account label, masked address and whether the driver has another account |
| Provider mark (`GoatProviderKind.resolveInstance`) | The driver decides. Instance id, name and model count only when the driver is missing |
| Colour dot (`GoatProviderInstanceBadgeGlyph.kt`) | Lower end corner, with a ring cut out of the mark |
| Model picker | One tab per account id. The card names the account and switches to the driver's other accounts. Favorites and Search rows name the account |
| Reasoning sheet, thread, new task and bot composers | Dot and account name, only when the driver has several accounts |
| Settings > Provider accounts | Accounts of a driver stand together. Add, edit and remove for Codex, Claude, Antigravity, Grok and Cursor |

The rules are in `features/threads/ProviderAccountIdentity.kt`, ported from `providerInstanceDisplay.ts` and `providers/view.ts`.

## Settings actions are hidden on current computers
`crates/goat2-host-ws/src/ws/phone_policy.rs` keeps `set_provider_instance`, `delete_provider_instance` and every `provider_auth_*` frame
`LocalUiOnly`, and no computer advertises the `provider_auth` capability. The app shows add, edit, remove and sign-in only with that capability.
The origin thread decided on 2026-12-24 to leave the host policy alone. Everything else in the table works with current computers.

## Decisions
- **Colours.** The computer has no field for an account colour, and the desktop app refuses to save one. A valid `accentColor` in the frame wins if one
  ever arrives, then a colour picked on this phone, then an automatic one for extra accounts. `set_provider_instance` does not carry the colour.
- **Automatic colours** start at a hash of the id and take the next free one of eight, so accounts of a driver differ up to eight extra accounts.
- **A sibling's name is never borrowed.** `ComposerModelOption.resolve` can answer with the same model of another account. `accountIn` then shows no
  account name or dot.
- **Adding.** The id stays with the dialog, so a retry after a lost answer writes the same account. An id that somebody else took is left alone. Then the
  app waits up to 15 seconds for the account to be listed and starts its sign-in.
- **Cancelling the sign-in keeps the new account.** The desktop app deletes it. On the phone it stays in the list with its own Remove.
- **Editing** sends the current on/off state, because the computer replaces it. A new colour alone sends nothing.
- **Addresses** are masked when the frame is read, also inside account labels. The reveal in Settings stays.

## Text that needs translation
String resources belong to AND-B29-L2, so these show in English until they are added. The first eight also need an entry in the Settings text catalog.
- `Add another account`
- `Edit account`
- `Automatic color`
- `The color is kept on this phone.`
- `Another account already has this name.`
- `Could not save the account.`
- `The account was added. Sign in to it from the list when it is ready.`
- `This deletes the account's settings and sign-in on %1$s.`
- `Use account %1$s` (screen reader label, `ModelPickerAccounts.kt`)

## Checks
- `:app:testPreviewDebugUnitTest` on JDK 17: tests 5073 skipped 20 failures 0 errors 0.
- `Beta29MultiAccountTest` (14) and `Beta29ProviderAccountManagementTest` (12). With six behaviours broken on purpose (driver first, borrowed account,
  tab key, on/off state, first account, capability) 9 of the 26 failed.
- Headless renders of the picker, composers and Settings in Light and Dark were looked at. They showed a white ring on the selected chip, now fixed.
- `node scripts/check-native-mobile-ratchets.ts --android` and `node scripts/check-discipline.ts`: see the review section.
- NOT RUN: a phone or emulator, a real paired computer, TalkBack, the dev and production variants.
- NOT RUN: add, edit and remove against a real computer. None accepts these frames from a phone. They ran against a fake bridge.

## Review
Plan audit (two rounds): four High findings on stale colours, a borrowed account, the on/off state and repeated adds, all settled before the build.
