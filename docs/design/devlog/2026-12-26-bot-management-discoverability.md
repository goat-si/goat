# Bot management discoverability

## Goal

Make bot management discoverable from BotSidebar rows, pinned tiles and the open
bot header. More actions must offer pin or unpin, Bot settings, Archive and
Delete permanently. Destructive actions must reuse the existing exact-name
dialog, hide for the protected main bot, preserve remote machine scope, and move
an active chat to the main bot after successful deletion.

## Baseline & Audit Evidence

- Observed baseline `178047d8e1` on 2026-12-26, clean at task start.
- `apps/web/src/bot-home/BotSidebar.tsx:182-283` had direct Pin or Unpin hover
  actions, with pinned-tile right-click unpinning immediately.
- `apps/web/src/settings/bot/DeleteBotDialog.tsx:16-51` and
  `apps/web/src/settings/bot/LifecycleCard.tsx:30-79` are the existing
  confirmation and archive-then-delete implementation.
- The sidebar entry must not statically import the lazy `bot` catalog. The
  management controller now loads that catalog at the action boundary before
  opening the existing dialog or issuing lifecycle commands, which keeps the
  production entry-isolation build green.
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
- Archive copy explains stopped work, canceled queued messages, paused routines,
  and retained conversation and notes. Undo calls `restore_bot` and uses the
  same resolved machine target.
- Pooled bots derive archived state from `poolProfile` only. Delete navigation
  follows the selected bot ID even when a cardless Hub member is temporarily
  omitted from chat selection. Undo toasts are keyed by bot and machine so a
  second archive cannot close the first bot's restore affordance.
- Keep mobile production files unchanged. The mobile audit found bot listing and
  settings parity with different IA, while permanent member deletion remains a
  desktop-oriented capability.
- Keep the branch based on the pinned baseline. The local `origin/goat2` ref
  advanced by 15 commits during the audit, and coordinator guidance says this
  PR targets `goat2` directly after the BotSidebar footer-dock lane lands.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip or landed SHA |
|---|---|---|---|
| `goat/c45c250b` | GOAT lane | Web bot management discoverability | `0c8697077f` implementation, `goat2` PR #7443 |

## Verification Proofs

- `pnpm -C apps/web exec vitest run --project unit --project unit-compiled src/bot-home/BotSidebar.test.tsx src/bot-home/BotManagementMenu.test.tsx src/bot-home/BotChat.test.tsx` -> 3 files, 28 tests passed.
- `pnpm --filter @goat2/web typecheck` -> exit 0.
- `pnpm check:i18n` -> 9 locales, 0 missing keys, 0 problems.
- `pnpm check:ratchets` -> exit 0. Changed-file ratchets pass, including file size and manual memo hooks.
- `git diff --check` -> exit 0.
- `pnpm -C apps/web test:browser src/bot-home/BotSidebarPinnedWidth.browser.test.tsx src/bot-home/BotSidebarSignals.browser.test.tsx` with `GOAT2_PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` -> 2 files, 25 tests passed.
- `pnpm --filter @goat2/web build` -> production Vite build completed successfully after moving the lazy bot catalog import to the action boundary.
- Real built-app Chromium smoke via `vite preview` and the cached Chromium shell -> English-light and Korean-dark screenshots captured under the task scratch folder. The More button measured 24px, the menu stayed inside `[data-v1-portal]`, and both screenshots had no menu overflow.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> NOT CLEAN due two existing unrelated `test-fixed-sleep` findings in `apps/web/src/host/cardStore.test.ts:60` and `apps/web/src/state/quietThreadShell.test.tsx:314`. No change in this slice touches those files.
- `scripts/pr-assets.ts upload ...` -> NOT RUN. The script is absent on this base. The repository's existing `scripts/pr-evidence-upload.sh` remains the available upload path if its contract applies.
- Independent C-Gate first round found four P1 blockers. All four were fixed and a fresh bounded C-Gate review was dispatched against the current working tree. Final verdict, CI and PR operations remain open.
- Final independent C-Gate review returned `VERDICT: PASS` with 0 P0/P1 blockers.
- Commit `0c8697077f` was pushed and PR #7443 was opened against `goat2` with no `ci:*` labels. The two English-light and Korean-dark menu screenshots were uploaded through `scripts/pr-evidence-upload.sh` in evidence commit `790ec91c717f9ed6cbe865450c6fd2fa1507e508`.

## Open Gaps

1. CI remains the repository-hosted follow-up. Do not merge while
   `GOAT2_MERGE_FREEZE=true`.
