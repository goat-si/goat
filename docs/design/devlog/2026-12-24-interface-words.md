# Interface words in every language

Lane W of the follow-up to #7249. The final audit found English words in the menus, the palette, the approval card, the
work log and many other places in every language but English.

## What was wrong

- `scripts/lib/web-i18n-hardcoded.ts` left out the files lifted from GOAT 1 and the bot screens. 866 texts in 145 files
  sat behind that exemption.
- The scan reads JSX, visible attributes and toasts. Words that reach the screen as data (menu items, work log titles,
  error messages) were out of its sight.
- Korean had two names for the inbox, and so did most other languages.
- Durations and clock times in a thread ignored the language and the time format setting.

## What changed

- The texts come from the catalogs, in nine languages, at render time. New words sit in lazy groups
  (`apps/web/src/i18n/groups/`), so the start bundle holds only what the first screen needs.
- `packages/goat2-client` keeps its English data for the other clients. The web app translates it where it shows it
  (`apps/web/src/i18n/workLabels.ts`, `apps/web/src/settings/fixedMessages.ts`).
- The inbox has one name per language. Korean uses 대기함.
- The strip under the composer keeps one row from 36rem on. Its labels are cut and show in full in a tooltip.
- `apps/web/src/i18n/koreanInterface.test.tsx` opens the thread menus, the palette, the approval card and a failed thread
  in Korean and fails on any English interface word. On its first run it found "Provider error" in the failed row.
- The scan covers the whole web app. Names, key names and sample values are listed in `HARDCODED_UI_KEEP` with a reason.

## Decisions

- Text for an agent stays English: review comment titles, the terminal context, stop and take over reasons.
- Names of products and models, commands, paths, and text from a provider or a person stay as they are.
- Five chat files are pinned to GOAT 1's bytes by tests. `apps/web/src/timeline/testing/interfaceWords.ts` records each
  changed place, and the pins and their checksums stay as they were.

## Limits

- The eight other languages were written by a language model. NOT RUN: a review by native speakers.
- `pnpm check:ratchets` fails on `host-core-src-lines` on the base too. This work does not touch the host core.
