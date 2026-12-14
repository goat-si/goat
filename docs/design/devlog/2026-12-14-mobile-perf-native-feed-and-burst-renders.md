# Mobile feed paging and burst renders

## Baseline and plan

Base `ad596c798b6ecee3d46904360973b4831402485c` on `origin/goat2`, branch `goat/b38d1271`. Follow #5982 with deterministic work counts. Run the mobile Vite react project (Metro compiler flags, jsdom, mocked platform and session boundaries), plus the pure native batch planner and reference reducer. Counts exclude mount unless specified. No device frame-rate claim.

## Eligibility audit

- Thread entry requires the flag, module and registered view. Empty or unready windows show RN. The adapter releases for setup, pending handoff, status lines, pre-revision-1 paging, bad palette, turn targets or local artifacts, pending delivery trouble, failed history anchoring or sender failure. Rich tool detail releases on expansion. Keep collapsed general work, ordinary messages, thinking, folds, toggles, sent status and diffs native.
- `threadFeedNativeRowMapper.ts` blocks HTML, MCP apps, viewed images, pending folds, guest pending, standalone compaction, handoff, secret request and human handoff, leading subagent or proposed plan, prominent work, question answers, failed errors, attachments, workflow opening, compaction commands, system users, context records, attribution, standing instructions, review comments and intent badges. These carry RN presentation or actions. No reason to relax them.
- Bot stays on RN when disabled, unregistered, opened from attention, released for Find or a row jump, opening unread, empty, unrenderable theme, invalid or duplicate rows, repeated refusal or delivery failure. Task cards on legacy or offline hosts, HTML, live visuals, tables, inline Markdown media and image/video attachments require RN. Open questions and failed sends use the RN dock. History alone currently forces RN even with #5988. Use the existing revision-1 asynchronous anchor, edge, inset and refresh API only when it can preserve the reading position.
- GOAT 1 at `916b5ccc1b2` passed shells directly to Home (`apps/mobile/src/features/home/HomeRouteScreen.tsx:325–370`) and filtered Bot work before its RN list (`apps/mobile/src/features/goat-bot/GoatBotScreen.tsx:438,785`). Native paging has no v1 equivalent.

## Red measurements

`pnpm --filter @goat/mobile test HomeList.render-isolation HomeRouteScreen.apk GoatBotNativeFeed.test GoatBotScreen.nativeFeed ThreadFeedNativeAdapter ThreadFeed.streaming-memo threadFeedNativeRowMapper ThreadDetailScreen.render-isolation` failed six tests. The 120-card route rebuilt 30 project option arrays and rendered 30 empty group sections (3,600 unused card projections). The list hook and recycler comparator rendered 30 changed rows. Fifteen Bot updates rendered 1,650 historical RN rows, 15 active rows and 15 editor controls. The header stayed quiet. Native Bot repeated 3,300 completed reply checks. The Thread mapper rebuilt 3,300 message rows. Revision-1 paging still selected RN. Test the final prepend, mixed rows and retry before enabling it.
