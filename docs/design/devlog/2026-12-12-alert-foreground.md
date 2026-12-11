# Alert foreground contrast

- Base: `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`.
- Rename and terminal error alerts use the semantic destructive foreground token, matching other text alerts.
- The empty-rename regression test failed on the base because the foreground class was absent, then passed after the change.
- Light and dark demo-host captures exercise the empty-rename alert; measured foreground/background contrast is 6.42:1 and 6.53:1 respectively.
- `pnpm run check:ratchets`: passed.
- `pnpm --filter @goat2/web typecheck`: passed.
- The full web suite was interrupted under memory pressure; a two-worker rerun reproduced two failures in `src/composer/V1ThreadComposer.test.tsx` and was stopped after the gate was known red. Running that test alone reports 2 failed and 10 passed: both failures expect the voice control immediately before Send.
- NOT RUN: complete web suite after the known failures; terminal error screenshots.
- NOT RUN: i18n catalog check; no strings changed.
