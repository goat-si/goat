# Bot Work modal safe areas

## Evidence and scope

The owner reported that the status bar covered Back and Details and obscured the task title on an iPhone. On `goat/125c8fbb`, the initial clean checkout matched fetched `goat2` at `73988aaa0f`. The following paths are relative to `apps/mobile/src/` at that revision.

- `Stack.tsx:715` registers the bot route. `features/goat-bot/GoatBotScreen.tsx:871` lays out its own chrome around Bot Work. The direct task modal at `features/goat-bot/MobileBotWork.tsx:832–850` copied the presenting tree's insets. A screen can consume those insets, as in `features/workspace/WorkspaceRootScreen.tsx:375–405`. The screenshot alone cannot establish which ancestor supplied zero.
- The Home sheet at `MobileBotWork.tsx:909–992` shares its overlay between the timeline and MobileBotPeek. GOAT 1 at `916b5ccc1b2:apps/mobile/src/features/goat-bot/MobileBotWork.tsx:890,976` used a page sheet and fixed peek spacing. It had no direct general timeline modal.
- Profile, package, template, file preview and message selection use page sheets. The briefing draft also uses a page sheet. The follow menu is a centered transparent overlay. None copies a presenting top inset into a full-screen header.

## Changes and checks

At `b925b873f8`, each Bot Work presentation measures its own native safe area. Android reuses MobileSheetSafeArea with keyboard avoidance. On iOS a local provider and native safe view use the presented bounds, including the bottom edge. Both peeks get the same content spacing. The step modal separately protects its bottom and sides. The header targets use 14 spacing units (49 at the configured 14-point rem).

- `pnpm --filter @goat/mobile test MobileBotWork.taskScreen.test.tsx MobileBotWork.offline.test.tsx` initially failed four rendered cases on the old implementation. All 49 passed after the fix. The direct cases use a consumed parent and check both controls, title, Details destination and Back dismissal.
- An early full run exposed test imports through the shared iOS sheet module. Keeping the wrapper in MobileBotWork and sharing the native fixture across its consumers resolved those failures. `pnpm --filter @goat/mobile test features/goat-bot/ SettingsGoatBotRouteScreen.test.tsx` passed 1,478 tests across 159 files.
- Mobile typecheck, Oxlint, i18n and discipline passed. `node scripts/react-compiler-bailouts.ts --app mobile` reported one existing diagnostic at `features/media-gen/MobileMediaViewer.tsx:99`. The same audit scoped to all 13 changed mobile files reported zero.
- NOT RUN: iOS Simulator and physical device checks. The coordinator owns Release Hermes verification on the pushed head, including a populated task, title clearance and tapping Back. Rendered tests model native insets and do not measure device pixels.
