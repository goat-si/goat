# Web i18n catalogs split into domain files (lane R1-L4)

Base `dea308cda0` (origin/goat2). Branch `goat2_r1_l4_i18n_split`.

## Why

The nine single-file GOAT 2 web catalogs (`apps/web/src/i18n/translations/<locale>.json`, 7522 keys each, 0.5-0.7 MB)
were the top merge-conflict file set: every pull request that added a string appended to the same nine files.

## What

- Layout: `apps/web/src/i18n/translations/<locale>/<domain>.json`, 119 domain files per language (every first key
  segment, plus `settings.<sub>` for the 30 settings subgroups of 10 or more keys; smaller settings groups stay in
  `settings.json`). A key lives in the file named after its longest dotted prefix. Files are canonical: keys sorted,
  2-space JSON, final newline.
- Runtime: a generated `translations/<locale>.ts` per language imports its domain files and spreads them. `index.ts`
  imports `en.ts` eagerly and `import()`s the other eight, so each language stays one lazy chunk.
  `WebTranslationKey` is still `keyof typeof en`.
- Registry: the English folder's file list is the domain registry. The 10-key threshold is used only when splitting a
  legacy single file, never recomputed, so adding keys never moves a subgroup. A key with no registered domain fails the
  check; `--fix-layout` then creates the file for its first segment (that one change touches the nine `<locale>.ts`).
- Tooling: `scripts/lib/web-i18n-layout.ts` (placement, a flat-JSON parser that keeps duplicate keys including escaped
  spellings, canonical rendering, aggregator generation, layout check, fixer, comparison).
  `pnpm check:i18n` / `pnpm check:ratchets` now also fail on a legacy single file, a non-canonical or duplicate-key
  file, a misplaced key, one key in two files, a domain file missing in a language or absent from English, and a
  `<locale>.ts` that does not import exactly its folder. `node scripts/check-web-i18n.ts --fix-layout` repairs the
  layout and refuses (writing nothing) on duplicates or conflicting values;
  `--compare-ref <ref>` compares every language with the catalogs at a git ref.
- Consumers: 40 imports of `translations/<locale>.json` in web tests and `providers/defaultSelection.ts` now import
  `translations/<locale>.ts`; the fs readers (`catalogs.test.ts`, `languageSwitch.screen.test.tsx`,
  `threadView.i18n.test.tsx`, `apps/desktop/src/desktopI18n.test.ts`, `apps/web/e2e/language-9.spec.ts`,
  `scripts/lib/{web,desktop}-i18n.test.ts`) read the merged folder. GOAT 1's lifted catalogs
  (`apps/web/src/v1/i18n/translations`, `scripts/v1-lift.d/i18n.txt`), the mobile catalogs and `gt.config.json` are
  unchanged.

## Proof

- `node scripts/check-web-i18n.ts --compare-ref dea308cda0`: all 9 languages EQUAL (7522 keys before and after,
  0 missing, 0 extra, 0 changed).
- Type identity: a scratch probe importing the base `en.json` compiled `Equal<keyof typeof oldEn, WebTranslationKey>`
  under `apps/web` `tsc`; the same probe with one extra key failed (TS2322). Probe removed.
- `scripts/lib/web-i18n-layout.test.ts`: negative fixtures for each layout problem, lossless and idempotent split,
  refusal without writes. `apps/web/src/i18n/catalogLayout.test.ts`: each `<locale>.ts` equals its folder's merge.
- Gates and bundle results: see the pull request's Verification section.

## Review round 1 (Terra, REQUEST_CHANGES on 48d318c2fa)

- P1: \`--fix-layout\` dropped a JSON key named \`__proto__\` (plain assignment hits the prototype setter) and then
  deleted the legacy file. Fix: keys must match \`CATALOG_KEY\` (the check reports others, the fixer refuses before
  writing) and every merge sets own properties. Regression test failed on 48d318c2fa, passes now.
- P2: the fixer took its registry from every language's folders, so a stray \`ko/a.b.json\` repartitioned English.
  Fix: English's files are the registry; a stray non-English file's keys move back to their English domain, and a
  non-English key no English domain holds makes the fixer refuse. Two regression tests, failing before, pass now.
