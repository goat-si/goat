# Compact web report rows

## Baseline and decision

The supplied 960 × 900 captures at fdf5020d277546f37dc11bd88f3a2c9fbf56e843 showed 90 px for one report and 282 px for three at a content width of 618 px. In that tree, `apps/web/src/components/chat/RemoteReportsCard.tsx:149-225` draws a separate preview below each title. `TimelineUserMessageRow.tsx:136-142` reserves an extra gap for the timestamp.

GOAT 1 at 916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4 folds agent messages and offers sender navigation in `apps/web/src/components/chat/TimelineUserMessageRow.tsx:291-292,477-488`. It has no dedicated report renderer to lift. The GOAT 2 delivery row already separates disclosure and navigation.

## Changes and checks

- Reuse `apps/web/src/timeline/CrossThreadRow.tsx` with one surface per message, dividers, status text and a separate open button. Keep the time and any GOAT observation in the expanded footer. Retain the existing queue signal, lookup guards and bot filter. All copy uses existing translations.
- The design review found one recessed group, no extra pills, readable status in grayscale, fixed action positions, shared keyboard controls, an 8 px gap and a desktop summary before the body. The demo measured 38 and 112 px. At 390 px the preview initially vanished. Registering the shared row in the Tailwind scan and reserving preview space fixed that.
- The report E2E reproduced a counted match with no searchable body, then four matches on invisible frame notices. Index the displayed Markdown in delivery order and expose each body once to Find. The same test also expected the old Copy submenu. The current order is covered by `apps/web/src/sidebar/threadMenu.test.ts:123-128` at the baseline. Only the assertion changed there.
- The focused web unit run passed 197 tests in 20 files. A demo with a local ID collision and a report naming another known machine stayed on the receiving thread and showed the unavailable message.
- cxc 0.7.0+codex.20261231060000 lint failed on the base and candidate. TimelineUserMessageRow fell from 841 to 837 code lines. UserTimelineRow stayed at 428 lines and 111 branches. The branch count of markdownThreadFindText fell from 50 to 47. Counts for visit and ThreadFind stayed at 43 and 85. The five-line comment finding in the E2E was removed. Repository ceilings are unchanged.

At 650b7183f612fc7be092743d08ea82ecde13b255 the focused unit, browser and E2E runs passed 197, 20 and 2 tests. Discipline had zero findings. The ratchet detected two native title tooltips. Move the full title and machine into the existing open button tooltip.

The independent review of 650b7183f612 found no blocking issues and identified a literal HTML search mismatch. At afe7cbca138137aa38a1ea02c521d6fe49b3c909 the E2E reproduced zero matches for visible text inside a tag. Both themes passed after using the report renderer’s literal HTML semantics in Find. Typechecking also identified an invalid null in the local test card, corrected to the absent machine value.

Final commit checks, independent review and theme captures are recorded on the Stage 1 PR.
NOT RUN: native builds and release suites are outside this web change.
