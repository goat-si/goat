# Android scheduled tasks and bot routines

Compared Android base `e04c94bd3fb` with RN `262794c8b540`, specifically `apps/mobile/src/features/settings/SettingsScheduledTasksRouteScreen.tsx`, `apps/mobile/src/features/goat-bot/MobileBotRoutines.tsx` and `packages/goat2-client/runtime/scheduledTasks/checkInPreset.ts`.

- `5202c25be9d` locks GOAT 2 run context and webhook editing. A signed webhook rotation requires confirmation. The editor discards the transient result on exit. The editor sends changed fields to the host so another client's edits survive.
- `28ea340aba9` scopes the scheduled list, creation and operations to permitted machines. `be7da0ab92c` adds check-ins bound to bot conversations, a prompt expander, management controls and removal confirmation. Preview shares task state with Settings for the Studio and Builder fixtures.
- Independent review found that the live client lacks the full bot service. `ffae70a014b` keeps the full chat for configured clients and opens the host's actual scoped session on other clients, using `BotProfile.sessionThreadId` from `crates/goat2-contracts/src/bot.rs`. The second review passed the revised selection path. Live task RPCs and the full bot service remain with the live-client lane.

Two failing editor regressions reproduced wrong-machine rotation and concurrent update loss. Under the host lock, `:app:compilePreviewDebugKotlin :app:testPreviewDebugUnitTest` with Wave12F, Wave8F and forbidden-glyph filters passed 192 tests at `ffae70a014b`, zero failures, errors or skips. The 14 new tests include read-only and older hosts, signed/unsigned and legacy webhooks, confirmation, scoped updates, creation and deletion.

NOT RUN: device, full build, screenshots and hosted checks per B1 scope. Consolidated validation should cover a bound and unbound roster, return from Edit to the selected bot, save and remove a weekday check-in, deny writes on read-only hosts and verify that only a confirmed signed rotation opens a single-use sheet.
