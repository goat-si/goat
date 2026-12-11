# Settings focus and narrow padding

- Base: `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`.
- Navigation buttons with inline `all: unset` suppressed the focus outline; the shared column used fixed side padding at narrow widths. Give the existing focus token priority over the reset and reduce the side padding with viewport width.
- The focused test failed both cases on the base and passed both after the change. Playwright on the demo host observed `outline: none` before and a solid 2px focus outline after in light and dark. At 390px, the Account page's shared column changed from 28px to 19.5px side padding in both themes.
- `pnpm --filter @goat2/web vitest run src/settings/settingsChrome.css.test.ts`: 2 passed. `pnpm --filter @goat2/web typecheck`: passed. `pnpm run check:ratchets`: passed.
- NOT RUN: `pnpm run check:i18n` (no strings changed).
