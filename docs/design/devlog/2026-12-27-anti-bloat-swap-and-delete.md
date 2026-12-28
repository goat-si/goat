# 2026-12-27: Swap-and-Delete, the rule, the guard and the first clean-up

Base `goat2` `07156248130`, branch `refactor/anti-bloat-retire-shadow-replacements`.

## Problem

New shared components and hooks were built and tested, but the real screens kept the old code, or the screens moved and the
old code stayed. `pnpm check:ratchets` did not notice, for three reasons in the old `ts-orphan-exports-and-stubs` scan:

1. It skipped every file that came from GOAT 1, which is where most of the old components were.
2. It searched for names, so a comment or another symbol with the same name counted as a use.
3. Dead modules that import each other counted as used.

## Rule and guard

- `AGENTS.md`: Swap-and-Delete under "Domain features and completion", and the replacement check under "Review rules".
- `ts-unreached-modules` (`scripts/lib/unreached-modules.ts`) follows real imports, one top-level declaration at a time, from
  the shipped entry points and the build scripts. Tests are never read. It replaces the old name scan, which is deleted; the
  "not implemented" throws keep their own seam, `ts-not-implemented-stubs` (0).
- The new seam starts at a frozen list of what is left, and only goes down. The old number (209) and the new one measure
  different things and cannot be compared.
- `scripts/check-discipline.ts` was read and left alone: it checks added lines one at a time and cannot see imports.
- Not covered by a guard: Rust, Swift and Kotlin. The review check applies there.

## What the census found

| Area | Finding | Result |
|---|---|---|
| Model picker (`components/chat/ProviderModelPicker`, `ModelPickerContent`, `ModelPickerSidebar`, `TraitsPicker`, `composerProviderState`) | Old. `providers/ModelChip.tsx` ships | deleted |
| Provider settings (`components/settings/ProviderInstanceCard`, `AddProviderInstanceDialog`, `ProviderModelsSection`, `ProviderSettingsForm` and their helpers) | Old. `providers/` ships | deleted |
| Usage charts and limits (`components/usage/UsageProviderChart`, `UsageLimitsPooled`, most of `UsageLimits`) | Old. `usage/` ships | deleted |
| First run (`onboarding/OnboardingFlow`, `OnboardingHomeChoice`) | Old. `WelcomePopup` ships | deleted |
| `agents/AgentTimelineSection`, `AgentRunningChip` | Never wired, and the 2026-12-08 clean-up already noted "design says drop" | deleted |
| Unused helpers in web, desktop, `@goat2/client` and `@goat2/shared` | Nothing shipped calls them | deleted |
| Unused constants, getters and wrappers in the Rust host crates | No mention in code, strings, tests or the native apps | deleted |

## What shipped screens had lost

Reading the dead code before deleting it showed five places where the swap had dropped behaviour. These are wired now:

- **Option shortcuts on keyboards such as Dvorak and AZERTY.** Nothing called `trackKeyboardLayout`, so macOS Option shortcuts
  ignored the letter printed on the key. `main.tsx` starts it. A Korean input source is unaffected (tested).
- **Reset credits in the interface language.** The translated `resetCreditsSummary` was only tested; the screen printed English.
- **Theme hooks `[data-slot="sidebar"]` and `[data-slot="sidebar-inner"]`.** Both are documented for people's themes, but only the dead
  sidebar wrote them. The shipped sidebar writes them now.
- **Model picker state in the terminal drawer** read a counter nobody raised. It now looks for the open picker.
- **`ProtectedSecretValue`** used a Tailwind class that was generated only because a deleted file also used it. It is registered.

## Round 2: decisions carried out

The coordinator settled the open items after #7582 landed (`27d6b18c795`).

| Item | What the code showed | Result |
|---|---|---|
| Tray residency: `trayResidency.ts`, `trayIcons.ts`, `residencyNotice.ts`, `MenuBarResidencyPrompts.tsx`, `residencyStore.ts`, the switch in Settings > General | The desktop app never offered the bridge, so the switch could not appear | deleted with 39 texts in nine languages; `residencyQuit` stays, the startup error dialog uses it |
| `HomeOfflineDockPrompt.tsx` | no caller | deleted |
| `wsBridgeAuth.ts` in the Chrome extension | the extension talks only through native messaging | deleted; the URL guard tests from the same file stay |
| Expired Discord and Telegram dedup keys | nothing removed them until the connection was deleted, so the tables only grew | fixed: removed every 128 dedup writes, as Slack does, on a counter of their own and at most 1,000 at a time |
| `keychain_write.rs` | the vault writes through `keyring_macos.rs`, under a new random name for each key, so a failed write cannot lose a key in use | deleted |
| `with_bridge_unbinder`, `consume_approved_draft_send_atomic`, `with_redact_rects` and six more helpers | shipped code does the job another way | deleted |
| `consume_install_receipt_atomic` | an install receipt only lets an untrusted turn ask again; activating a connector always needs its own approval | deleted, and the comment that called receipts single-use is corrected |
| CI labels in `AGENTS.md`, `MAINTAINERS.md`, `landing-speed.md` | they still asked for `ci:*` labels on every PR | PRs merge on the hosted fast checks |

### Round 2 checks

At `87ea7beb04c`, which includes `goat2` `00f9891604`. Every remaining failure also fails on that base.

- Pass: typecheck, ratchets, parity, discipline, unwired seams (494 / 494), package tests, workspace Clippy, and the library and
  integration tests of `goat2-board`, `goat2-client-cache`, `goat2-host-channels` (523) and `goat2-host-connectors`.
- Fail, same on the base: desktop 4 of 2920, scripts 4 of 1013, Chrome extension 1 of 133, `goat2-host-kit` 1 of 532,
  `goat2-host-cua` 218 and one that hangs (167 because macOS secure input was on). Web 12 of 13597 in the full run: the two files
  pass alone, and one of them also failed on the base.
- The dedup tests failed before the fix and pass after it.
- Independent review of `4c3a3aabd6f`: no P0 or P1. One P2, the unbounded clean-up, is fixed. The other, batch landing described
  differently in `MAINTAINERS.md` and `AGENTS.md`, is older than this change and still open.
- NOT RUN: CI, end-to-end tests, iOS and Android builds, the packaged app, Linux and Windows, and tests of crates that only depend on
  the changed ones.

## Left for a decision or a later change

- Native screen recording (`start_native_recording`, `stop_native_recording`): the macOS helper has the other half. Ship it or remove both.
- 204 public Rust items whose name appears nowhere but at their definition. Some have security names, so each needs a check for missing
  wiring first. A first pass over the second half confirmed no missing wiring and left most rows undecided.
- The two `ForeignExtensionIframesInDocument` functions.
- `cards_query` and `ShellCardQuery` in `goat2-client-cache`: unused, but marked as a frozen layout.
- `packages/channels-bridge` first looked unused. It is the Cloudflare worker behind the channel sign-in, so it is an entry point.
- Files in open pull requests, client parity pairs, wire contracts, and TypeScript that native code cites as its reference.

## Follow-up lane: iOS and Android

Starts after #7560 and #7569 land: both change the same screens. Nothing under `apps/mobile-ios` or `apps/mobile-android` changed here.

The candidates come from a search for names, taken before those two pull requests. They are not findings yet. The search cannot see
calls the system makes (`applicationDidEnterBackground` is on the list), calls through a protocol or interface, or generated FFI code.

| App | No use found | Used only by tests | Most candidates in |
|---|---|---|---|
| iOS | 341 | 505 | Features/Threads 176, Settings 76, LiveView 62, Core/Transport 56, PRs 49, Library 40 |
| Android | 304 | 555 | core/ffi 246 (check for generated code first), features/threads 108, settings 51, library 39 |

1. Search again on the `goat2` tip of that day, and leave out generated code, system callbacks, overrides and protocol members.
2. Confirm each candidate has no caller, then delete it together with the tests that cover only it. The app has to build.
3. Android `assets/pele-mermaid-1.8.0.js` and `assets/live_visual/chart_runtime.js` are loaded by file name. Look for the name in strings
   before calling them unused.
4. Capture the touched screens in Light and Dark from the head, as AGENTS.md section 8 asks.

## After the review

An independent review of `2c6e1fe378d` found no P0 or P1 and three P2 points. All three are fixed:

- A use inside code nothing runs no longer counts, in the entry file too.
- An unread constant whose value comes from a call keeps that call's import in use.
- The check that the terminal's symbol font loads moved from the deleted component's test to `terminalPasteConfirm.browser.test.tsx`.

Merging #7575 showed one more fault: code that only moved to another file was reported as new. An entry now follows a move, one
for one, and the count still cannot rise. The list went from 599 to 505, mostly because #7575 removed the same leftovers.

A later look at every removed test case found two that also covered code that stays: the `/clear` check of the bot chat and thread
screens, and the system tray wording on Windows and Linux. Both are back.

## Verification

At `25fc7d673e3`, the merge with `goat2` `714c5fa9f4`, unless a line says otherwise. "Same on the base" means the same tests failed on
`origin/goat2` on the same machine.

| Check | Result |
|---|---|
| Typecheck, `check:ratchets`, unwired seams (505 / 505) | pass, at `76f32c2cb9` |
| Client parity, discipline, web-flat, package tests, workspace Clippy | pass |
| Web unit tests | 13562 pass, 12 fail in the full run; those two files pass when run alone (one is a 5 s timeout) |
| Desktop tests | 2921 pass, 4 fail, same on the base |
| Script tests | 1007 pass, 4 fail, same on the base |
| Terminal browser tests | pass |
| `goat2-host-cua` and `goat2-host-memory` library tests, at `fa83ee618ec` | 218 + 1 fail and one hangs, same on the base; 167 of them because macOS secure input was on |
| End-to-end tests near the deletions, at `be64386c852` | 84 pass, 58 fail, same on the base |
| Built CSS against the base, at `4a2c374b1b` | no class a shipped screen uses is missing |

- NOT RUN: iOS and Android builds, the packaged app, Linux and Windows, CI, and Rust library tests after the last merge.
- Open: the "Use reset" button beside the reset credits is still English in every language.
