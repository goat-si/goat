# 2026-12-07 — Built-in skill fixes for browser and computer use

The Nightly `.3` dogfood sweep (Section 5 of the post-patch sweep report) found ten places where the built-in `browser`, `screen-code` and `computer-use` skills told agents something the runtime does not do, or left out a rule agents needed. This change corrects the skill text only; no runtime behavior changed. Every line was checked against the code that answers the call.

## What changed

| # | Problem seen in the sweep | Fix | Checked against |
|---|---|---|---|
| 1 | Argument order differs between `tab.type` and `tab.select`; `waitFor({ download })` was documented but is refused; a `timeoutMs` inside the condition fails | Method signature list in the browser skill, the screen-code browser section and `references/workflows.md`. `select` takes `value`, `{ value }` or `{ label }` (there is no `index`, and the browser helper refuses multi-select `values`); `download` removed from the waitFor lists and documented as `unsupported` | `crates/goat2-screen-cell/src/prelude.js` (`type`, `select`, `upload`, `waitFor`, condition key list); `crates/goat2-host-screen/src/screen/tabs.rs` `parse_condition` |
| 2 | `tab.drag({x,y},{x,y})` refused; `evaluate` return shape and the missing `setTimeout` undocumented | Positional drag takes elements or two `[x, y]` screenshot points; `{ x, y }` points go through `tab.drag({ from, to })` or `{ path }`. `evaluate` returns the raw value. Cells pause with `sleep(ms)` | `prelude.js` `drag`, `checkTarget`, `evaluate`, global `sleep`; `crates/goat2-screen-cell/src/protocol.rs` (`__sleep`) |
| 3 | Clicking a button that opens `confirm()`/`prompt()` hung until the deadline on Nightly `.3` | Current builds return once the dialog opens; observe the pending `dialog`, answer with `tab.dialog(...)`, never click again; same recovery after an older build's `deadline`/`unknown_outcome` | `apps/browser-helper/src/pageAdapter.ts` `raceWithDialog`; `tabActions.ts` (pending dialog in observations, `dialog` op) |
| 4 | `redaction_refused`, `stale_generation`, `field_mismatch`, `params_not_allowed` missing from `references/errors.md` | New "Browser tab refusal codes" section; `stale_generation` recovers through a fresh `tab.observe()` | `crates/goat2-contracts/src/screen_relay.rs` `ScreenTabRefusalReason`; `tabs.rs` `unwrap_tab_outcome`, `refusal_step`; `tabActions.ts` |
| 5 | A `confirmed` type on an `interactiveOnly` ref left the field empty | Never trust `confirmed` alone; if nothing changed, take a full `observe()` and use its ref | Sweep evidence (government form case) |
| 6 | A page exception inside a read-only `evaluate` came back as `unknown_outcome`, contradicting "reads change nothing" | `errors.md` explains that `evaluate` counts as an input and when it is safe to evaluate again | `tabs.rs` `TabMethod::effecting` (`Evaluate` is effecting); `tabActions.ts` `evaluate` |
| 7 | TextEdit's text area lost its `[n]` number; a second-window `setValue` said `confirmed` without changing text | Prefer `{ id }` whenever a row lists `id=`; read back the target window after multi-window `setValue` | `prelude.js` `element` (id lookup); sweep evidence |
| 8 | `workflows.md` batching example used `app.click("7")` while real rows look like `[38] AXButton (2) [id=Two]` | Example uses ids from the latest observe and explains the row format | `crates/goat2-host-cua/src/cua/desktop/tree_text.rs` (line format), `tree_state.rs` |
| 9 | Background `cmd+q` and `app.menu` quit refused with `window_not_key` | Bring the app to the front, quit, release foreground, or tell the person | `crates/goat2-host-cua/src/cua/refusal_routing.rs`; `prelude.js` `bringToFront`/`endForeground` |
| 10 | Coupang returned an empty challenge stub without CAPTCHA text | A loaded page with 0 characters of body text, title equal to URL and small HTML is a suspected block: stop with `POLICY_BLOCKED` and the evidence, zero retries | Sweep evidence |

## Files

- `crates/goat2-host-skills/src/skills/builtin.rs`: screen-code browser section, browser skill (new "Method signatures" section, interactiveOnly, dialog, evaluate and empty-stub rules), macOS computer-use host notes.
- `crates/goat2-host-skills/src/skills/references/errors.md`, `workflows.md`, `sites.md`, `apps.md`.

The resident L0 cores (`<browser>`, `<computer_use>`, `<screen_code>`) are unchanged, so their byte budgets are unaffected.

## Limits

Items 5, 7 (the second-window `setValue` case) and 10 rest on sweep observations rather than a code path; the skill text describes the observed behavior and the safe response. The `confirm()` hang in item 3 was a Nightly `.3` limit that current source already fixes (`raceWithDialog`); the text keeps the recovery path for older builds.

## 2026-12-07 addendum (`goat2_neon_skills_hotfix` on `13216bdf7a`)

### Audit & Fixes

- **Corrected false `confirm()` / `prompt()` dialog claim**: `1d2e72ff28b` stated that clicking a button that opens `confirm()` or `prompt()` "returns once the dialog opens (older builds could hang until the deadline)". While `apps/browser-helper/src/pageAdapter.ts:935` (`raceWithDialog`) races Playwright clicks against `dialog`, desktop `<webview>` tabs on `13216bdf7a` still block until the call deadline until `BD-209-R1` lands. Updated `crates/goat2-host-skills/src/skills/builtin.rs` (`SCREEN_CODE_SKILL_MD`, `browser_skill_md`) and `crates/goat2-host-skills/src/skills/references/sites.md` to state honestly that a click opening `confirm()` or `prompt()` may block until deadline (`deadline` / `unknown_outcome`) or return with the dialog pending, and to observe and answer via `tab.dialog("accept" | "dismiss", promptText?)` in the next step without retrying the click.
- **Added inline PDF guidance**: documented in `builtin.rs` (`SCREEN_CODE_SKILL_MD`, `browser_skill_md`) and `references/sites.md` that `tab.read()` may return empty on Chromium's closed Shadow DOM PDF viewer and to use `tab.fetch(url)` or inspect the network request / download instead.
- **Added `screen.tab()` selector keys and `:popup:<n>` rule**: verified against `crates/goat2-screen-cell/src/prelude.js:224-225,315-323,1929` (`__tabQuery` and `__only('tab query', query, ['tabId', 'url', 'mentionId', 'identity'])`) and `apps/desktop/src/preview/PopupLifecycle.ts:293` / `apps/desktop/src/preview/automation/AutomationPopupBridge.ts:188,216-254`. Documented in `builtin.rs`, `references/sites.md`, and `references/workflows.md` that `screen.tab(...)` accepts only `tabId`, `url`, `mentionId`, `identity` (never pass a raw `listTabs()` entry object directly; pass `{ tabId: entry.tabId }`) and that `:popup:<n>` managed popups must be bound via `{ tabId: entry.tabId }` rather than a bare string (since `:` triggers the URL-scheme heuristic).
- **Added regression test**: `skills::builtin::tests::browser_skill_guidance_is_honest_on_dialogs_pdfs_tab_selectors_and_popups` in `crates/goat2-host-skills/src/skills/builtin.rs`.

### Verification

- Observed now: `scripts/disk-preflight.sh` -> ok; `cargo fmt --check` -> exit 0; `cargo test -p goat2-host-skills` -> 49 passed, 0 failed.
- `NOT RUN:` full workspace Rust test suite, TypeScript checks, and Playwright/Electron E2E (skill-text and `goat2-host-skills` unit-test slice only).
