# UX2 accessibility

R9 and R14, based on `origin/goat2` at `4015c4297ab64139a606f73dd1d506994b1c51fb`: enlarge the terminal row close target to 24px and expose the right-panel browser tab's audio control via M and its context menu. GOAT 1 uses a 16px terminal close target and a mouse-only audio button.

Before the fix, `ux2-terminal-target.spec.ts` failed 1 test (width 16, expected at least 24); `panelKeyboard.browser.test.tsx` failed 1 test (shortcut was Delete, expected M). A menu visibility regression also failed 1 test (mute item present on a silent tab). After the fix, the terminal test and 12 browser tests passed.

Local checks: `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`, `bun scripts/check-discipline.ts`. Screenshots are PR evidence, not repository files.

NOT RUN: packaged desktop app with a real host, full CI, mobile (outside this UI-only scope).
