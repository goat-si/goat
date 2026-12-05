# Lane goat2_p6_appearance (P6-A)

Scope: PRD part6 done condition 1 and the theme/appearance part of the part6 appearance page. Settings > Appearance
Light / Dark / System repaints the rail, bot home, a thread and Settings at once. A VS Code color theme `.json` becomes
GOAT 2 color tokens, can be selected and survives a restart. Built-in themes, font size and motion settings.
TS-only, light check, self-landed with `scripts/lane-merge.sh`. GOAT 1 bar: `goat-si/goat` @ `916b5ccc1b2`.

## Audit (origin/goat2 `3663813b1b`, 2026-12-05)

| Item | State | Evidence on goat2 | This lane |
|---|---|---|---|
| Light / Dark / System repaints rail, bot home, thread, Settings at once | LANDED | `474574fafe` (theme store, zero-flash boot), `6c24a11f24` (dark tokens across rail, sidebar, header, composer, settings); only a unit test and an `html.dark` class check proved it | `apps/web/e2e/appearance-modes.spec.ts`: reads the painted background at a grid of points (rail column included) on bot home, a thread and Settings in Light, Dark, System+OS dark and System+OS light. Passed on first run, so no fix was needed |
| VS Code theme `.json` converts to GOAT 2 tokens | PARTIAL | `v1/seam/goat2/appearanceThemeImport.ts` was a GOAT 2 rewrite: it refused themes without `editor.foreground` or with a dim one, copied translucent VS Code colors raw, left every unmapped role at GOAT's neutral defaults, read one file at a time and never paired Light/Dark files | Slice 1 |
| Imported theme selectable and survives a restart | LANDED, PARTIAL for paired themes | host `client.json` sync (`8568d0312f`, `67a9b55dae`) plus the local cache; the local cache dropped a theme's Light/Dark variants | Slice 1 |
| Built-in themes | LANDED | `packages/shared/src/themePalettes.ts` lifted verbatim (`palette.txt`), palette radio group in Settings > Appearance | none |
| Open VSX theme search | OPEN | no `openVsxThemes.ts` / `ThemeSearchSection` on goat2 | Slice 2 |
| Font size | LANDED | `978a1f96ef` (GOAT 1 TypographySettings, FontFamilyPicker verbatim) | none |
| Motion | PARTIAL | Reduce motion sets `html[data-reduced-motion]` (CSS animations and transitions), but bot faces animate with the Web Animations API and only read the OS setting | Slice 1 |
| `appearance.theme_read` / `appearance.theme_set` MCP | LANDED (host) | `crates/goat2-host-core/src/appearance/{mcp,sanitizer,store}.rs`, `f67ade672d`, `bfae1a1cad` | out of scope (host work) |
| Theme editor | deferred by the PRD (second phase) | `themeEditorStore.ts` seam only | none |
| Background image, glass, window material | removed by the PRD | Settings shows the removal note | none |

## Slice 1: GOAT 1 VS Code import, paired themes, faces follow Reduce motion

- GOAT 1's converter is lifted verbatim (`scripts/v1-lift.d/appearance.txt`): `vscodeThemeImport.ts`, `themeCopy.ts`,
  `themeIdFromName.ts` and GOAT 1's own `vscodeThemeImport.test.ts` (40 cases, green unchanged). Its `./themePalette`
  import reaches the seam `v1/seam/themePalette.ts`, which now carries v1's color math and theme file parser verbatim
  (line ranges cited in the file). `culori` and `jsonc-parser` are added to `apps/web` at GOAT 1's versions.
- `appearanceThemeImport.ts` sends VS Code themes and GOAT 1 theme files (`version: 1`) through that converter and turns
  the result into GOAT 2 palette tokens (same roles, hex, `custom-<id>`). GOAT 2's native role JSON keeps its own path.
  The old hand-written VS Code key map is gone. The file limit is GOAT 1's 256 KB.
- Several files can be chosen at once. As in GOAT 1's ThemeImportDialog, same-named themes are told apart by file
  name and a Light and a Dark file of one family become one theme with both variants. The local cache keeps the
  variants, so a paired theme is whole on the next start before the host answers.
- A VS Code file without a name is named after its file name; a pasted one gets a numbered name ("VS Code theme 2")
  so it never replaces an earlier import (light check R1 P1).
- Bot faces stop moving when Settings > Appearance > Reduce motion is on, not only when the OS asks.
- Tests: `v1/seam/goat2/vscodeThemeImport.screen.test.tsx` (red first: refused file, refused dim foreground; pairing and
  restart), `face.browser.test.tsx` "stops the moving face when Reduce motion is on in Settings" (red first),
  `e2e/appearance-modes.spec.ts`.

## Not done here

- Host work (BLOCKED-on-host only if asked for): none needed for condition 1. The `appearance.theme_*` paths exist on the host.
