# Bot management discoverability

## Goal

Make bot management discoverable from BotSidebar rows, pinned tiles and the open
bot header. More actions must offer pin or unpin, Bot settings, Archive and
Delete permanently. Destructive actions must reuse the existing exact-name
dialog, hide for the protected main bot, preserve remote machine scope, and move
an active chat to the main bot after successful deletion.

## Baseline & Audit Evidence

- Original audit baseline was `178047d8e1`. The final implementation is rebased
  onto merged `origin/goat2` at `a130c3a6b4`, which includes #7433, #7183 and #7435.
- `apps/web/src/bot-home/BotHomeRows.tsx` now owns ShelfTile and HomeRow. The
  management menu is wired into shelf tiles, bot Home rows, search results and
  the open-bot header.
- `apps/web/src/settings/bot/DeleteBotDialog.tsx:16-51` and
  `apps/web/src/settings/bot/LifecycleCard.tsx:30-79` are the existing
  confirmation and archive-then-delete implementation.
- The sidebar entry must not name a `settings.bot` string or import a dialog that
  does: the entry runs before the lazy `bot` catalog registers.
  `apps/web/src/bot-home/botLifecycleDialogs.ts` holds both dialogs and those
  strings, and the controller loads it on the first Archive or Delete.
- `crates/goat2-contracts/src/subscribe/client_frame_providers_bots.rs:455-587`
  documents archive stopping work and delete requiring an archived member bot.
- Independent Plan Audit initially found four P1 gaps. A bounded replacement
  re-audit on `178047d8e1f692f29ae49391674d4ee6a939891a` returned `VERDICT: PASS`
  with no P0/P1 blockers after the plan amendments. The first reviewer's
  re-audit channel was unavailable with `capability_denied`, so the replacement
  reviewer used a bounded source list.

## Decisions

- Use the existing styled `contextMenuFallback.ts` and
  `openContextMenuFromKeyboard` path. This keeps right-click, ContextMenu key,
  Shift+F10, Escape and `role="menu"` behavior in one shared implementation.
- Keep delete dialog, busy state and error state in a Workspace-owned controller
  so archive-triggered row removal cannot dismiss a pending destructive action.
- Resolve remote pool targets from `card.machine` or verified
  `avatarMachineId` plus `poolProfile`. Disable management actions that need a
  machine when neither local ownership nor a verified remote machine exists.
- Keep pin and unpin operations on `botPins.ts` host commands. The header and
  Home rows no longer use local-only `ui.pinned` state for management actions.
- Archive copy explains stopped work, canceled queued messages, paused routines,
  and retained conversation and notes. Undo calls `restore_bot` and uses the
  same resolved machine target.
- Busy or waiting bots require confirmation before archive. The active bot
  moves to main after archive and returns after successful Undo. Undo uses the
  shared 10-second toast timeout, which pauses on hover and keyboard focus in
  the existing toast provider.
- An idle-looking bot is also treated as busy when any open session or chat tab
  is not hydrated into a card yet. This prevents archive from bypassing
  confirmation while the host is still delivering activity state.
- Pooled bots derive archived state from `poolProfile` only. Delete navigation
  follows the selected bot ID even when a cardless Hub member is temporarily
  omitted from chat selection. Undo toasts are keyed by bot and machine so a
  second archive cannot close the first bot's restore affordance.
- Remote Undo intent is queued by machine and bot. It waits for a post-archive
  roster transition and a current restored row before moving selection back,
  including the case where the bot disappears before Undo is clicked.
- Archive omission is recorded before the restore command resolves, so an
  already-restored row cannot consume the intent before restore success.
- Menu actions re-resolve the current machine-scoped roster row at selection
  time, so a chat tab added while More is open cannot bypass the busy guard.
  Cardless selected rows use the verified roster machine for active-bot
  navigation.
- Keep mobile production files unchanged. The mobile audit found bot listing and
  settings parity with different IA, while permanent member deletion remains a
  desktop-oriented capability.
- Rebase onto the merged `goat2` tip after #7433 landed. Duplicate pre-#7433
  commits were skipped during the rebase, while the management commits were
  replayed on the merged source.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip or landed SHA |
|---|---|---|---|
| `goat/c45c250b` | GOAT lane | Web bot management discoverability | `a8c16e01c1` final lifecycle, roster and stale-pin fix on `a130c3a6b4`, PR #7443 |

## Verification Proofs

- `pnpm -C apps/web exec vitest run --project unit src/bot-home/BotSidebar.test.tsx src/bot-home/BotManagementMenu.test.tsx src/bot-home/botHomeModel.test.ts src/bot-home/BotChat.test.tsx src/settings/bot/BotSettings.test.tsx` -> 5 files, 83 tests passed on `a8c16e01c1`.
- `pnpm --filter @goat2/web typecheck` -> exit 0 on `a8c16e01c1`.
- `pnpm check:i18n` -> 9 locales, 16836 keys, 0 missing keys, 0 problems after merging #7435 catalog entries.
- `pnpm check:ratchets` -> exit 0. React Compiler bailouts are 0 / 0 on `a8c16e01c1`.
- `git diff --check` -> exit 0.
- `pnpm -C apps/web test:browser src/bot-home/BotSidebarPinnedWidth.browser.test.tsx src/bot-home/BotSidebarSignals.browser.test.tsx` with the installed Chromium 1255 shell -> 2 files, 23 tests passed.
- `pnpm --filter @goat2/web build` -> production Vite build completed successfully on the visual-equivalent source head `0febd30686`, transforming 9256 modules. The final source tip build was NOT RUN because the primary host overload hold remained active.
- Real built-app Chromium evidence from the same post-#7433/#7435 visual state covers EN-light and KO-dark sidebar More and right-click menus, ShelfTile and HomeRow More and right-click menus, the main-bot menu, the multi-bot group row without lifecycle actions, delete confirmation, the 168px-sidebar viewport, and an actual inspector resize drag to 441px. The final lifecycle fixes are command/roster timing changes with no visual surface changes. The current final Vite build remains a separate follow-up because the overloaded primary host held heavy work.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings on `a8c16e01c1`.
- `scripts/pr-assets.ts upload ...` -> NOT RUN because the script is absent on this base. `scripts/pr-evidence-upload.sh` uploaded 14 images in evidence commit `de8d1b8396879b25aa2723ac1450edde51d50749`; each raw URL returned HTTP 200.
- Independent C-Gate first round found four P1 blockers. Fresh reviews found three additional P1 races, followed by remote Undo timing, resolver-null, delete cleanup and scoped navigation fixes. The final C-Gate review is PASS on `a8c16e01c1`, with 0 P0/P1 blockers.
- The parent source head received the fresh final C-Gate PASS, and the docs-only final tip was independently confirmed with no production changes.
- PR #7443 remains Draft against `goat2` with no `ci:*` labels. Real-build evidence is uploaded and linked from the PR body.

### Merge with goat2, 2026-12-27

- Merged `origin/goat2` `0ce2afeb5d` as `34b299fdb6`. `BotSidebar.test.tsx` keeps goat2's sidebar-scoped App
  connections count (#7471) and this branch's menu tests.
- The full web unit suite on that merge had 1 failure in 13091 tests: `src/i18n/catalogGroups.test.ts`. The branch had
  it before the merge; the focused runs above never included that file. Fixed as described in the audit section.
- Fixed with it: Escape did nothing in the archive question, Archive stayed enabled after the host went away, and a
  header pin that failed said nothing. The first two have tests in `BotSettings.test.tsx` that failed before the fix.
- `node apps/web/scripts/check-entry-bundle.mjs` -> passed, 0 lazy English keys in the entry.
- The checks on the final head are in the PR.

## Open Gaps

1. CI remains the repository-hosted follow-up. Do not merge while
   `GOAT2_MERGE_FREEZE=true`.
