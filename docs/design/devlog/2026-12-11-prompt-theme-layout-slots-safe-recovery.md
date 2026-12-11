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
- Every accepted agent write still goes through the 15 second review (D5), so even with the toggle on, a theme the
  person never confirmed reverts.
- Tradeoff, stated plainly: with the toggle on and `full-access`, an agent can show a theme for up to 15 seconds
  without asking. The sanitizer still blocks hidden protected UI, resource URLs and low contrast, and the review
  banner sits outside the themed tree, so the worst case is a 15 second ugly screen.

### D2. Typed layout slots are part of the theme record

`AppearanceLayoutSlots` (all optional, absent = today's look) rides on `EnvironmentThemeRecord.layout` and
`AppearanceThemeSetInput.layout`:

| Slot | Values | Default |
|---|---|---|
| `composerStyle` | `floating` \| `docked` \| `minimal` | `floating` |
| `toolbarDensity` | `compact` \| `default` \| `comfortable` | `default` |
| `cornerRadius` | `sharp` \| `default` \| `soft` | `default` |
| `sidebarStyle` | `default` \| `compact` | `default` |
| `chatWidth` | `narrow` \| `standard` \| `wide` | `standard` |
| `toolbarVisibility` | map of accessory -> bool | all shown |

- Because layout lives on the record, saved presets (`customThemes`), history snapshots and Reset all carry it.
- Input decoding is strict: an unknown slot value is refused by serde (`invalid_params`) and by the catalog schema.
  Persisted decoding (`client.json`) is lenient per field: an unknown value or accessory from a newer build is dropped,
  so a downgrade never freezes `client.json`.
- `toolbarVisibility` keys: hideable accessories are `attach`, `voice`, `contextStrip`. Protected keys (`send`,
  `stop`, `approval`, `auth`, `settings`, `modelPicker`, `runtimeMode`, `usage`) set to `false` are refused with
  `PROTECTED_UI_HIDDEN`; any other key is refused with `CSS_PARSE_ERROR` (detail names the key). No new rejection code:
  the 7 codes keep their meaning. Pure validation lives in `goat2-host-kit` (`appearance_layout.rs`), called from the
  `theme_set` precheck and from the person's custom theme check.
- Raw CSS rules are unchanged: `display`, `visibility`, `opacity`, `z-index` stay blocked for agent CSS. Slots are
  applied by GOAT's own stylesheet.
- Web/Desktop: root attributes `data-composer-style`, `data-toolbar-density`, `data-corner-radius`,
  `data-sidebar-style`, `data-toolbar-hidden` (space-separated accessories), set only for non-default values, read by
  token overrides in `index.css`. `chatWidth`: the person's own Chat width setting wins when it is not the default;
  otherwise the theme's `narrow`/`wide` sets `data-chat-width` (`narrow` is new, `wide` reuses the existing value).
- Mobile: the same slots map to layout tokens (composer radius and inset, control gap, corner radius) read by the
  mobile composer.

### D3. A layout-only theme is valid

`theme_set` with only `layout` (no colors) keeps the current colors: the host merges an absent `colors`/`variants`/`css`
with the current environment theme when the theme id is unchanged. Web keeps a host environment theme with no
`canvas`/`text` as a colorless theme (default palette colors + its layout) instead of dropping it.

### D4. Snapshot history on the host (last 10)

`ClientAppearanceSettings.themeHistory: AppearanceThemeSnapshot[]` (newest first, at most 10) and
`themeReview?: { snapshotId, startedAt }`. A snapshot holds the prior `themeId` and `environmentTheme`.

- `theme_set` (set or clear) and the person's Reset or Restore push the state they replace.
- Person actions ride on `update_appearance` as one optional `themeAction` (closed, tagged):
  `keep {snapshotId}` clears the review if it still names that snapshot; `revert {snapshotId}` restores it only while the
  review still names it (a no-op after another window kept it, so two windows cannot fight); `restore {snapshotId}`
  restores any history entry; `resetToDefault` clears the environment theme and `themeId`. Restore and Reset push the
  current state first, so they are undoable too.
- An unknown snapshot id is `invalid` (message names the field). Older hosts refuse the unknown field
  (closed frame), so clients send `themeAction` only when the host advertises `appearance_theme_actions/1`.

### D5. Layer 1: 15 second review in a protected root

When `themeReview` is present, Web/Desktop render a review bar in its own React root mounted on `document.body`
outside the app tree, styled with inline literal colors (no theme tokens, no theme CSS selectors can reach it:
it carries `data-goat2-protected-root`, and the sanitizer already refuses selectors other than the theme scope). It
shows the theme name, a live countdown, Keep, Save preset, Undo. The countdown starts when the bar first shows in
that window (a window opened later gets the full 15 seconds). Timeout or Undo sends `revert`; Keep sends `keep`;
Save preset adds the theme to `customThemes` under a new id and sends `keep`. Any window's Keep clears the bar
everywhere through the host push.

### D6. Layer 2: Settings and Command Palette

Settings > Appearance gets "Recent themes" (up to 10 snapshot rows with Restore) and "Reset to default". The Command
Palette gets "Reset appearance to default".

### D7. Layer 3: native Desktop escape hatch

View > "Reset Appearance to Default" with accelerator `CmdOrCtrl+Alt+Shift+R` (a menu accelerator: handled by the main
process before the renderer, so broken page styles cannot hide it). It sends `goat:appearance-reset` to the main
window; the renderer runs the same reset as Settings. If the renderer is gone (crashed), the main process reloads it
with `?safeAppearance=1`.

### D8. Layer 4: boot safe mode and crash-loop fallback

- `?safeAppearance=1` (and the Desktop `--safe-mode` launch flag, which adds it) is read by `theme-boot.js` before
  any app style: it sets `data-safe-appearance` and a session flag; the palette, theme CSS and layout appliers then
  paint the default look. A protected bar offers Reset to default and Exit safe mode.
- Crash loop: `theme-boot.js` counts boots that start with a custom palette cached; the app clears the count once it
  has run 10 seconds. At 3 unfinished boots the next boot starts in safe mode and says why.

### D9. Mobile follows the host environment theme

Mobile reads `read_appearance` and `appearance_updated` through its host client. While the host's `themeId` names
the environment theme, its colors (by appearance, variants first) map onto mobile theme variables, and its layout
slots onto mobile layout tokens; otherwise the person's mobile palette stays.

## Plan (files)

1. Contracts: `crates/goat2-contracts/src/appearance.rs` (slots, snapshot, review, action, lenient decode),
   `subscribe/client_frame_settings_projects.rs` + `closed_frames.rs` (`themeAction`), codegen, TS generated.
2. Kit: `crates/goat2-host-kit/src/appearance_layout.rs` (pure slot validation + tests).
3. Host: `goat2-host-core/src/appearance/{mcp,store,client_patch}.rs` (layout, merge, history, review, actions),
   `host-ws` dispatch, capability `appearance_theme_actions/1`.
4. Catalog: `crates/goat2-host-mcp-catalog/src/catalog/appearance.json` (layout schema, guide, one-call example).
5. Web: `appearanceLayout.ts` (apply slots), `appearanceSafeMode.ts`, `AppearanceReviewRoot.tsx`,
   `AppearancePromptRow.tsx`, history/reset rows, palette item, `theme-boot.js`, `index.css` tokens, 9 locales.
6. Desktop: menu item + accelerator, IPC, preload bridge, `--safe-mode`.
7. Mobile: host appearance feed, environment theme -> variables, layout tokens in the composer.

## Verification plan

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
| `goat2_feat-custom-design-mcp-layout-slots-safemode` | this lane | everything above | (pending) |

## Verification Proofs

(pending)

## Open Gaps

(pending)

