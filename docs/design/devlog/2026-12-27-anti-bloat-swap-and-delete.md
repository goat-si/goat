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

## Left for a decision or a later change

- Closing the window to the tray: `apps/desktop/src/tray/trayResidency.ts`, `trayIcons.ts`, `residencyNotice.ts`,
  `onboarding/MenuBarResidencyPrompts.tsx`. Wiring it changes what closing a window does.
- `onboarding/HomeOfflineDockPrompt.tsx`: no caller.
- `apps/chrome-extension/src/wsBridgeAuth.ts` and the two `ForeignExtensionIframesInDocument` functions: security code nothing
  shipped calls. Kept until someone confirms where that check happens.
- Rust functions nothing calls that look like missing wiring: `prune_expired_dedup_keys`, `prune_expired_dedup`,
  `with_bridge_unbinder`, `consume_install_receipt_atomic`, `consume_approved_draft_send_atomic`, `with_redact_rects`, and
  `write_keychain_item_with_default_backoff` (the retry for a failed keychain write). Native screen
  recording (`start_native_recording`, `stop_native_recording` in `cua/engine/reliability_rpc.rs`) has checks and tests but no caller.
- iOS and Android: name-scan candidates only. Open pull requests touch the same screens, and a native change needs a build and
  screenshots.
- `packages/channels-bridge` first looked unused. It is the Cloudflare worker behind the channel sign-in, so it is an entry point.
- Files in open pull requests, client parity pairs, wire contracts, and TypeScript that native code cites as its reference.

## Verification

See the pull request body for the commands and results at the final head.
