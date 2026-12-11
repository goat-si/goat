# Prompt-driven custom design: theme_set layout slots and 4-layer safe recovery

## Goal

A person (or an agent acting on their prompt) restyles GOAT 2 in one `appearance.theme_set` call: colors,
light/dark variants, and a small set of typed layout slots (composer, toolbar density, corners, sidebar, chat
width, optional composer accessories). Web, Desktop and Mobile follow the same host record. No result is a
one-way door: every agent-applied theme opens a 15 second review that reverts on its own unless the person keeps
it, the last 10 themes can be restored, Reset to Default is one click (Settings, Command Palette, native Desktop
menu and shortcut), and a boot safe mode skips custom appearance before any custom style is applied.

## Baseline & Audit Evidence

Baseline: `origin/goat2` @ `552e2015e1` (2026-12-11). Observed by reading code at that commit:

- `crates/goat2-contracts/src/appearance.rs`: `EnvironmentThemeRecord {id,label,appearance,colors,variants,css,updatedAt}`,
  `AppearanceThemeSetInput` (`deny_unknown_fields`), 7 `CssSanitizerErrorCode`s.
- `crates/goat2-host-core/src/appearance/mcp.rs`: policy gate `ensure_agent_theme_writes_enabled` first, then id/label/
  appearance/colors/variants/CSS checks, then `fence_and_authorize_write`, re-check of the toggle under the fence, then
  `AppearanceStore::set_environment_theme`, which also sets `themeId` to the new theme (store.rs:410).
- `crates/goat2-host-core/src/control/gate.rs:192`: `appearance.theme_set` has `full_access_bypass: true`. In the default
  `full-access` runtime mode the write runs with no per-call approval; elsewhere the person gets an inline approval.
- `crates/goat2-contracts/src/settings.rs:622`: `enableAgentThemeWrites` defaults to `false`; person-only
  (`goat2-host-ports/src/control/settings.rs:458`).
- Web paints a palette only while `themeId` names it (`apps/web/src/appearanceThemeImport.ts:753` `resolvePaletteColors`).
  Host pushes reach every window through `appearance_updated` (`apps/web/src/appearanceHostSync.ts`).
- Web drops a host environment theme without `canvas` + `text` (`recordToImportedTheme`), so a layout-only write would
  vanish today.
- `data-chat-width` is already a person setting (`comfortable|wide|full`, `apps/web/src/hooks/useAppearancePrefs.ts:147`).
- Mobile never reads host appearance: `apps/mobile/src/features/settings/appearance/*` only knows built-in palettes.
- Desktop: `apps/desktop/src/window/DesktopApplicationMenu.ts` builds the View menu; no appearance escape hatch.
- Boot: `apps/web/public/theme-boot.js` sets light/dark before React mounts; nothing can skip custom appearance.

## Decisions

### D1. Agent theme writes stay off by default; the prompt bar is the one-click consent

`enableAgentThemeWrites` keeps its `false` default and `AGENT_THEME_DISABLED` stays the first gate. Reason: under the
default `full-access` runtime mode `appearance.theme_set` runs without a per-call approval
(`full_access_bypass: true`), so turning it on by default would let any agent in any thread, including one
following injected text, restyle every surface without the person asking. Instead:

- Settings > Appearance > "Customize with a prompt" is the one-click path: submitting a prompt (or a starter chip)
  is the person's explicit request, so it turns the toggle on (shown inline: "This also allows agent theme changes")
  and opens a new chat with the prompt in the composer. The person still presses Send.
- The rejection message an agent sees names that path, so an agent can tell the person what to click.
- Every accepted agent write still goes through the 15 second review (D3), enforced by the host, so even with the toggle on, a theme the
  person never confirmed reverts.
- Tradeoff, stated plainly: the toggle is ongoing permission for every agent on this host, not only the prompt that
  turned it on; the prompt row says so and the same Settings row turns it off. With the toggle on and `full-access`,
  an agent can show a theme for up to 15 seconds without asking; the sanitizer still blocks hidden protected UI,
  resource URLs and low contrast, and the review bar sits behind a shadow boundary, so the worst case is a 15 second
  ugly screen that reverts by itself.

### D2. Typed layout slots are a separate agent-owned field

`AppearanceLayoutSlots` (all optional, absent = today's look) is a top-level `ClientAppearanceSettings.layout` and an
optional `AppearanceThemeSetInput.layout`. It is independent of the color theme, so a layout-only request never
touches colors (whatever palette is active, built-in, imported or environment, stays):

| Slot | Values | Default |
|---|---|---|
| `composerStyle` | `floating` \| `docked` \| `minimal` | `floating` |
| `toolbarDensity` | `compact` \| `default` \| `comfortable` | `default` |
| `cornerRadius` | `sharp` \| `default` \| `soft` | `default` |
| `sidebarStyle` | `default` \| `compact` | `default` |
| `chatWidth` | `narrow` \| `standard` \| `wide` | `standard` |
| `toolbarVisibility` | map of accessory -> bool | all shown |

- `theme_set` semantics: `colors`/`variants`/`css` present -> publish the environment theme (unchanged behavior);
  `layout` present -> replace the layout (`{}` = defaults); neither absent field is touched; `clear: true` clears both.
  A call with neither colors nor layout keeps today's behavior.
- Input decoding is strict (serde enums, `deny_unknown_fields`; the catalog schema lists the enums). Persisted decoding
  of `layout` is lenient per field, so a value written by a newer build is dropped, never a reason to freeze the file.
- Downgrade safety: `layout`, `themeHistory` and `themeReview` are top-level keys of `settings`. An older build keeps
  unknown top-level keys through its `extra` map (`ClientAppearanceSettings.extra`, `#[serde(flatten)]`) and writes
  them back, so a downgrade never silently erases them. Nothing new is nested inside `EnvironmentThemeRecord`.
- `toolbarVisibility` keys: hideable accessories are `attach`, `voice`, `contextStrip`. Protected keys (`send`, `stop`,
  `approval`, `auth`, `settings`, `modelPicker`, `runtimeMode`, `usage`) set to `false` are refused with
  `PROTECTED_UI_HIDDEN`; any other key with `CSS_PARSE_ERROR` (detail names the key). The 7 codes keep their meaning.
  Pure validation lives in `goat2-host-kit` (`appearance_layout.rs`).
- Raw CSS rules are unchanged: `display`, `visibility`, `opacity`, `z-index` (and every other hiding or layout property
  in `is_hiding_or_layout_property`) stay blocked for agent CSS. Slots are applied by GOAT's own stylesheet.
- Web/Desktop: root attributes `data-composer-style`, `data-toolbar-density`, `data-corner-radius`, `data-sidebar-style`,
  `data-toolbar-hidden` (space-separated accessories), set only for non-default values and read by token overrides in
  `index.css`. `chatWidth`: the person's own Chat width setting wins when it is not the default; otherwise the slot's
  `narrow`/`wide` sets `data-chat-width` (`narrow` is new, `wide` reuses the existing value).
- Mobile: the same slots map to layout tokens (composer radius and inset, control gap, corner radius).

### D3. Host-owned review with a last-confirmed baseline (Layer 1, host side)

`ClientAppearanceSettings.themeReview?: { generation, snapshotId, expiresAt }` and
`themeHistory: AppearanceThemeSnapshot[]` (newest first, at most 10; a snapshot is `{id, savedAt, themeId?,
environmentTheme?, layout?}`). All transitions are pure functions in `goat2-host-kit` (`appearance_review.rs`) run
inside one `AppearanceStore::update_client` call, so each is atomic against the file and the watchers.

- Agent write (`theme_set`, any kind) with no review open: snapshot the current confirmed state into history, open a
  review `{generation: n+1, snapshotId, expiresAt: now + 15s}`.
- Agent write while a review is open: the baseline snapshot stays (the unconfirmed interim theme never becomes a
  recovery point and never enters history); `generation` increments and `expiresAt` is kept (a hard deadline: writes
  never extend it). Every transition first settles a review whose `expiresAt` has passed (revert, then apply), so a
  write landing after the deadline starts a new review against the reverted state. An unconfirmed state is therefore
  on screen for at most 15 seconds per review; an agent that keeps writing is stopped by the toggle in D1.
- The review records the state it applied (`applied: {themeId?, environmentThemeUpdatedAt?, layout?}`), updated by every
  agent write. Expiry and `revert` restore the baseline only while the current state still equals `applied`; if
  anything else changed it (an older build that does not know `themeReview`, a path that forgot to close it), the
  review closes without restoring, so a person's newer change is never overwritten. Tested with a file written as an
  older build would (review present, `themeId` changed, no review update).
- Expiry is the host's job: `theme_set` arms a timer for that generation; `Host::open` reverts a review whose
  `expiresAt` already passed and arms a timer for one still running, so a closed, crashed or offline client, a phone
  only session or a host restart still reverts. Clients only display the deadline. If the revert write fails, the
  review stays and the next read retries (logged, never silent).
- Person actions (`update_appearance.themeAction`, closed and tagged), all conditioned on the review `generation` read
  inside the same update:
  - `keep {generation, saveAs?: {id, label}}`: closes the review; with `saveAs` the current environment theme is copied
    into `customThemes` in the same write (a stale generation saves nothing).
  - `revert {generation}`: restores the baseline and closes the review; a stale generation is a no-op (answered with
    the current value), so two windows or devices cannot fight.
  - `restore {snapshotId}` (history row) and `resetToDefault`: push the current confirmed state first (undoable), apply,
    and close any open review.
  - Any other person change of `themeId` closes an open review (the person chose; the baseline stays in history).
- Unknown snapshot ids or stale generations never write.

### D4. Protected review UI (Layer 1, client side)

Web/Desktop render the review bar inside a closed shadow root on a custom element appended to `<html>` (outside
`<body>` and the app tree) with `all: initial` on the host and a self-contained stylesheet that uses no `var()`.
Selectors in theme CSS cannot cross a shadow boundary; inherited custom properties are not read; and the sanitizer
already refuses every property that could hide, move, clip or filter the host element. It shows the theme name, the
host deadline countdown, Keep, Save preset, Undo. A browser test injects adversarial theme CSS (generic
`[data-slot]`, `button`, `*`, root variables) and checks the bar keeps its colors and stays clickable. Mobile shows the
same review (Keep / Undo) as a native banner.

### D5. Layer 2: Settings and Command Palette

Settings > Appearance gets "Recent themes" (up to 10 snapshot rows with Restore) and "Reset to default"
(`resetToDefault`: clears environment theme, `themeId` and layout). The Command Palette gets "Reset appearance to
default".

### D6. Layer 3: native Desktop escape hatch

View > "Reset Appearance to Default", accelerator `CmdOrCtrl+Alt+Shift+R` (menu accelerator: handled by the main
process before the renderer, so broken page styles cannot hide it). It sends `goat:appearance-reset` to the main window;
the renderer runs the same reset as Settings. If the renderer is gone, the main process reloads it with
`?safeAppearance=1`.

### D7. Layer 4: boot safe mode and crash-loop fallback

- `?safeAppearance=1` (and the Desktop `--safe-mode` launch flag, which adds it) is read by `theme-boot.js` before any
  app style: it sets `data-safe-appearance` and a session flag; the palette, theme CSS and layout appliers then paint
  the default look. A protected bar offers Reset to default and Exit safe mode.
- Crash loop: `theme-boot.js` counts boots that start with a custom palette cached; the app clears the count once it has
  run 10 seconds. At 3 unfinished boots the next boot starts in safe mode and says why.

### D8. Mobile follows the host

Phones may send `read_appearance` and receive `appearance_updated` with the `orchestration:read` scope (the scope they
already need to read threads); they may send `update_appearance` only with a `themeAction` and no other field, and
only with `settings:write` (the theme list and palette stay desktop-owned: any other field is `LocalUiOnly`). The
push task starts only for a pairing holding `orchestration:read`; revoking the pairing closes the connection and with it
the push. Tests: read-only pairing (no action), no-scope pairing (no read, no push), full pairing (read, push, action). The host advertises this with
`host_status.appearanceReview` (local UI and phones), which also tells clients the host understands `layout`,
`themeHistory`, `themeReview` and `themeAction`; clients never send `themeAction` to a host without it (older hosts
refuse unknown fields on the closed frame). While the host's `themeId` names the environment theme, mobile maps its
colors (by appearance, variants first) onto mobile theme variables; the layout slots map onto mobile layout tokens.

### D9. Out of scope, stated

Appearance stays per host for local windows and paired phones, as today: there is no remote machine (Pen) appearance
panel on `origin/goat2`, and agents on another machine already reach that machine's `appearance.theme_set` through its
own MCP. Adding a remote Appearance page is a separate change.

### D10. Sidebar rows, composer layout and typography (owner addition 2026-12-12)

Three more optional slots in `AppearanceLayoutSlots`, all inside the same `layout` field, so one `appearance.theme_set`
changes colors, structure and fonts together and the 15 s review, theme history, Reset and safe mode cover them with
no new state:

- `sidebarRowLayout`: `slim` (one line per thread), `compact` (two lines for active and pinned threads, one for
  settled: the existing `auto`), `card` (two-line cards plus a third line with branch and model, new in
  `SidebarThreadRow`). Mapped onto the person's own row setting in `sidebarRowLayout.ts`; the person's setting wins
  when it is not its default (same rule as `chatWidth`).
- `composerLayout`: `stacked` (today), `inline` (input and control row on one row, wrapping when narrow),
  `compact-bar` (controls gathered at the right of a tighter bar; the access, model and effort labels stay, after
  the C-Gate delta flagged hiding them). Applied as
  `data-composer-layout` with GOAT's own CSS; Send and Stop are never hidden. Combines with `composerStyle`.
- `typography`: presets `uiFont` (system, pretendard, inter, serif, mono) and `monoFont` (system, jetbrains, sf-mono,
  geist-mono) map to installed-font stacks; `uiFontFamily` / `monoFontFamily` name any font installed on the device;
  `fontScale` multiplies the person's sizes, clamped by the host to 0.90..1.15 (non-finite is `CSS_PARSE_ERROR`).
  Local names: trimmed, 1..64 characters of Unicode letters or digits, spaces, `-`, `_`, `.` (`is_safe_font_family`
  in `goat2-contracts`, used by the host-kit check and by the lenient persisted decode, which drops an unsafe stored
  name; `sanitizeLocalFontFamily` on the web repeats the rule). Anything else (quotes, `;`, braces, `\`, newlines,
  `/*`, `url(`, `@import`, commas) is `CSS_PARSE_ERROR`. Rendered as `"<name>", <preset>, <default stack>` through
  the existing `applyAppearanceFontVariables`; no `@font-face`, no URL, no CSP change, no network. The person's own
  fonts in Settings > Appearance > Typography (which already take any installed font) win over the agent's.
- Settings > Appearance shows "Fonts from the agent's theme" when a theme names local fonts, with a non-blocking hint
  for a font this device lacks. The check uses `isFontFamilyAvailable` (canvas metrics) after `document.fonts.ready`:
  `document.fonts.check()` reports uninstalled system fonts as available, so it cannot drive the hint.
- Mobile ignores the three new fields (typed as optional; the mapper reads only the earlier slots). Phone text scale
  and phone fonts are a follow-up with their own simulator evidence.
- MCP: `appearance.json` lists the fields; the listed tool stays under the 4,000-byte ceiling by keeping detail in
  the guide; a full-restyle example shows colors + slim rows + inline docked composer + a local code font.
- Downgrade safety (C-Gate delta P1): a persisted layout keeps what this build cannot read. `from_lenient_value` puts
  unknown keys and undecodable values (top level and inside `typography`) into a `preserved` map that serializes
  back flattened and is never read from input, so an older build that rewrites `client.json` (a settings write, an
  expiry, a restore) keeps a newer build's slots in the active layout, every history entry and the review baseline.
  No build on `origin/goat2` has the layout decoder yet, so this guards every later slot; the one deliberate drop is
  an unsafe local font name.

## Plan (files)

1. Contracts: `crates/goat2-contracts/src/appearance.rs` (slots, snapshot, review, action, lenient decode),
   `subscribe/client_frame_settings_projects.rs` + `closed_frames.rs` (`themeAction`), `host_frame_status.rs`
   (`appearanceReview`), codegen + TS generated.
2. Kit: `crates/goat2-host-kit/src/appearance_layout.rs` (slot validation), `appearance_review.rs` (pure transitions).
3. Host: `goat2-host-core/src/appearance/{mcp,store,client_patch}.rs`, expiry timer + open-time sweep,
   `goat2-host-ws` dispatch, phone policy, appearance push to phones, status flag.
4. Catalog: `crates/goat2-host-mcp-catalog/src/catalog/appearance.json` (layout schema, guide, one-call example).
5. Web: `appearanceLayout.ts`, `appearanceSafeMode.ts`, review shadow root, prompt row, history/reset rows, palette item,
   `theme-boot.js`, `index.css` tokens, fake host, 9 locales.
6. Desktop: menu item + accelerator, IPC, preload bridge, `--safe-mode`.
7. Mobile: host appearance feed, environment theme -> variables, layout tokens, review banner.

## Review log

- C-Gate delta round 1 (on `a6d5e2304b`): BLOCK, 1 P1 (an older build's lenient layout decode erased newer slots in
  the layout, history and review baseline on its next write; fixed with the `preserved` map, D10), P2 `fontScale`
  schema bounds refused values the host clamps (bounds removed, clamp described), P2 `compact-bar` hid the access and
  model labels (they stay now). Round 2 (on `a597a64fef`): APPROVE, 0 P0/P1. P2 fixed forward later: a future
  non-boolean `toolbarVisibility` entry is filtered, not preserved (`appearance.rs` lenient decode); preserving it
  needs that field's own preserved map.
- C-Gate round 2 (on `3b457522b7`): APPROVE, 0 P0/P1; each round-1 P1 verified.
- C-Gate round 1 (codex gpt-6.1-terra high, on `11df11063c`): BLOCK, 4 P1, fixed in `3b457522b7`: a window's first-sync
  upload no longer treats a host with an agent layout, review or history as fresh (it would have closed the review as
  a person's choice); `parseAppearanceRead` kept only the old fields, so a window opened mid-review lost layout and
  review until the next push (found while proving the first fix; now kept); the phone feed waits for
  `host_status.appearanceReview` and subscribes before its first read; the review timer retries with backoff while a
  review is open instead of stopping after 12 failures.
- A-Gate round 2 (on `4be3be8e05`): BLOCK, 3 P1, fixed here: hard deadline + settle-before-write (D3), review bound
  to its applied state (D3), phone scopes `orchestration:read` / `settings:write` with tests (D8), mobile simulator
  evidence in the verification plan. Two plan rounds used (AGENTS.md cap); the final C-Gate re-checks these.
- A-Gate round 1 (codex gpt-6.1-terra high, on `e7526d0cbf`): BLOCK, 5 P1. Fixed in this revision: host-owned expiry
  (D3), last-confirmed baseline across overlapping writes (D3), shadow-root isolation with adversarial test (D4),
  top-level storage for downgrade safety (D2), phone read/push/action policy and mobile review (D8). P2s: generation-
  conditioned actions and atomic Save preset (D3), layout separate from colors so no merge (D2), capability gating +
  fake host + mixed-version tests (D8, plan), remote parity stated (D9). P3: consent scope wording (D1).

## Verification plan

Mobile: `apps/mobile/src` production changes require a populated Hermes simulator screenshot (AGENTS.md section 8):
the paired E2E (`node scripts/mobile-paired-e2e.ts --platform ios`) runs on a Mac host in the mesh, seeded with an
environment theme + layout + open review, and the screenshot goes up with `scripts/pr-evidence-upload.sh`.


RED first: Rust contract round trip + lenient decode; kit slot validation (protected keys, unknown keys/values);
host MCP tests (layout set, layout-only merge, history cap 10, review set, keep/revert race, restore, reset, toggle
off still `AGENT_THEME_DISABLED`); web unit (layout attrs, chat width precedence, safe mode, crash strikes), browser
(review countdown reverts at 15s with fake timers, Keep, protected root unaffected by theme CSS), Settings prompt row;
desktop menu template and IPC tests; mobile mapping tests. Gates: `cargo test` on touched crates,
`python3 scripts/check-layers.py --manifests`, `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm -r typecheck`,
`node scripts/check-discipline.ts origin/goat2 HEAD`, Playwright light + dark before/after screenshots.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_feat-custom-design-mcp-layout-slots-safemode` | this lane | everything above | see the PR head |

## Build notes (2026-12-11/12)

- Contracts: `AppearanceLayoutSlots` (+5 enums), `AppearanceThemeSnapshot`, `AppearanceThemeReview` (with `applied`),
  `AppearanceThemeAction`, `AppearanceThemeSaveAs`; top-level `layout`, `themeHistory`, `themeReview`,
  `themeReviewGeneration` on `ClientAppearanceSettings` (lenient decode); `layout` on `AppearanceThemeSetInput`/
  `Result`/`ReadResult`; `themeAction` on the closed `update_appearance` frame; `host_status.appearanceReview`.
- Pure logic in `goat2-host-kit`: `appearance_layout.rs` (slot checks), `appearance_review.rs` (review state machine,
  person patch, timer loop), `appearance_theme_set.rs` (theme_set planning). `goat2-host-core` keeps the policy gate,
  run fence, store write, open-time sweep and timer spawn.
- Phones: `read_appearance` with `orchestration:read`; `update_appearance` with only `themeAction` and `settings:write`;
  every other appearance write stays local-UI only; the push checks the live grant before each frame.
- Web: `appearanceLayout.ts` + slot CSS in `lift-entry.css` (the v1 CSS scope rewrites `:root[x]`, so the rules lead
  with `[data-v1]:is([x] *)`); review/safe bar in a closed shadow root under `<html>` below the top bar (first placed at
  the bottom, where it covered the composer's Stop: moved); `theme-boot.js` safe mode and crash strikes; Settings rows;
  palette item; fake host review semantics.
- Desktop: View > Reset Appearance to Default (`CmdOrCtrl+Alt+Shift+R`, registered accelerator), crashed page reload in
  safe mode, `--safe-mode`.
- Mobile: `HostAppearanceBridge` (mounted in navigation, so the startup provider imports no session state) feeds the
  provider; host colors win while `themeId` names the environment theme; composer radius/shadow/docked and attach/voice
  tokens; Keep/Undo banner; Reset in Settings > Appearance. Mapper started by a delegated child (partial, reviewed).

## Verification Proofs

Observed on the branch (Linux lane machine):

- `cargo test -p goat2-contracts` all suites ok (`appearance_frames` 8/8 incl. theme actions closed, strict layout
  input, lenient persisted decode keeps unknown top-level keys); `--test generated` ok after bless.
- `cargo test -p goat2-host-kit --lib appearance_` 23 passed (layout + review state machine: hard deadline, baseline
  kept across writes, applied-state guard, stale generations, history cap 10, restore/reset undoable).
- `cargo test -p goat2-host-mcp-dispatch --lib appearance` 6 passed, incl. host reverts with no window open and a review
  left by a stopped host reverted at open with unknown keys kept. Mutation check: disabling the revert in
  `settle_review` made exactly those two fail.
- `cargo test -p goat2-host-core --lib appearance` 15 passed; `cargo test -p goat2-host-ws --lib` 336 passed (phone scope
  test: read-only, no-scope and full pairings).
- `cargo clippy -p goat2-host-kit -p goat2-host-core --lib`: no new warnings.
- Web: `vitest --project unit src/appearance/` 11 passed; `--project browser src/appearance/` 1 passed (hostile
  page-wide !important CSS cannot recolor, resize, cover or disable the review bar); Playwright
  `e2e/appearance-prompt-design.spec.ts` light + dark passed with screenshots; `pnpm --filter @goat2/web typecheck` ok.
- Desktop: `node --test` menu + safe mode + i18n 20 passed.
- client-runtime: `appearanceMethods.test.ts` + unify + rpc tests 20 passed.
- Mobile: `tsc --noEmit` ok; appearance, catalogs, startup graph, providers, composer tests 62 passed.
- `pnpm check:i18n` 0 problems (9 locales); `pnpm check:ratchets` exit 0; `python3 scripts/check-layers.py --manifests`
  0 violations; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

D10 (2026-12-12, sidebar rows, composer layout, typography):

- RED: the new `appearance_frames` tests failed to compile before the contract types existed (unresolved imports and
  fields); now `cargo test -p goat2-contracts` all suites ok (`appearance_frames` 11/11, incl. local family round trip
  and an unsafe stored name dropped on decode).
- `goat2-host-kit` appearance 30 passed (CJK/Hangul/Latin names accepted; quotes, `;`, braces, `\`, newline, `/*`,
  `url(`, `@import`, `,`, `<`, 65 chars refused with `CSS_PARSE_ERROR`; non-finite scale refused; scale clamped;
  typography alone is a layout-only write). `goat2-host-mcp-catalog` 14 passed (listed tool under 4,000 B).
- `cargo test --no-fail-fast -p goat2-host -p goat2-host-mcp -p goat2-host-ws -p goat2-host-kit appearance` exit 0;
  `goat2-host --test phone_ws` 22 passed. Its `phone_appearance_frames_are_local_ui_only` still asserted the
  pre-D8 rule (phones refused `read_appearance`); renamed and updated to D8: the owner-scoped phone reads, and
  `themeMode` / `themeId` writes from a phone stay `not_authorized` with nothing written.
- Web: `appearanceReview.live.test.tsx` + `sidebarRowLayout.test.ts` 29 passed (composer attribute, quoted local
  font before the stack, scale, Reset clears fonts and attributes, unsafe names never rendered, person-wins row
  rule); written with the code, not RED-first. Playwright `appearance-prompt-design.spec.ts` 3 passed: light + dark
  full restyle (serif UI, slim rows, inline docked composer, colors on every surface, review bar, D2Coding "not found"
  hint) and `card` rows with the third line + `compact-bar`.
- Inherited from the base head `2409684058` (reproduced with these edits stashed): `V1ThreadComposer.test.tsx` "voice
  immediately before send" (4 runs), `ComposerPrimaryActionPolish.browser` pinned bot tile ring,
  `sidebarProjectScope.performance.browser`. `projectSettingsMenu.test.tsx` failed once in the 111-file run and
  passed alone twice (load).

Not RED-first: the contract and kit tests were written with the types in the same step (the host-level tests and the
mutation check above are the red/green proof).

Failures that came from `origin/goat2`, not this branch: mobile `SettingsGoatBotRouteScreen.test.tsx` (`__DEV__`
undefined at import; reproduced with goat2's own `apps/mobile`) and two React Compiler coverage entries
(`useMobileBotAvatarActions.ts`, `MobileMediaProvidersSheet.tsx`) that goat2 fixed in #5296, merged in afterwards.

NOT RUN: iOS Simulator / Android emulator paired E2E (this Linux machine has none; see Open Gaps), cross-platform full CI.

## Open Gaps

1. Mobile simulator evidence: a Mac in the mesh must boot `GOAT Dev iPhone` with the Hermes build of the PR head, pair
   it with `scripts/mobile-paired-e2e.ts`, seed an agent theme + layout + open review, and upload the screenshot with
   `scripts/pr-evidence-upload.sh`. Until then the PR Evidence check reports `missing_mobile_simulator_screenshot`.
2. Fixed after owner feedback ("show the whole app change"): palettes reached only the tokens `applyThemePaletteToDom`
   set on `<html>`, and every `[data-v1]` boundary redeclares the lifted tokens, so most surfaces kept the default look
   (pre-existing for every imported theme). `appearancePaletteScope.ts` now maps the palette onto the DESIGN.md
   `--surface-*`/`--fg-*`/`--border-*` layer and writes one `[data-v1]` stylesheet while a palette is active (values pass
   `isSafeCssColor`: no `;{}<>\\"'`, no `url(`, must parse as a color). The e2e asserts the well, the sidebar sheet and
   the composer paint the theme colors in light and dark.
3. Remote machine Appearance page (D9): out of scope.
