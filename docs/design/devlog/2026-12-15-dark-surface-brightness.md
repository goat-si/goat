# Dark surface brightness · #5292

## Goal and scope

Web and Desktop share the renderer. Make the default dark theme easier to separate on dim displays.
Keep the current paint at zero. Leave Light, safe appearance, named and imported palettes intact.
Mobile owns separate preferences (apps/mobile/src/lib/appearancePreferences.ts:19), so this device
preference needs no shared contract, host write or mobile edit.

## Plan and audit on f228f8aa9b743b7a67e3d2d946b7d9bb012c2644

1. Reuse the accessible slider pattern from GOAT 1 at 916b5ccc1b2,
   apps/web/src/components/settings/AppearanceSettingsPanel.tsx:274. That control adjusts contrast.
   Here add a separate labelled 0–100% range, live value and reset under the mode chooser in
   apps/web/src/AppearanceSettingsScreen.tsx:499. Explain the default dark palette scope in all
   settings catalogs. Keep the existing High Contrast control independent.
2. As with reduced motion (apps/web/src/hooks/useAppearancePrefs.ts:49), keep a device-local
   goat2:dark-brightness integer, no migration. Absent or malformed means zero, clamp finite values,
   remove on reset. Reflect changes immediately, including storage events and clear. Surface write
   failure in Settings. Restore at first paint in apps/web/public/theme-boot.js and at initialization.
   Scope the root override to resolved dark (including System), default palette and normal boot.
   Clear stale overrides on switching and keep Desktop theme-color in sync with the shell.
3. Keep apps/web/src/app.css:163 unchanged at zero. Interpolate each sRGB channel independently
   from shell/sidebar/well/card/popover/user bubble #0E1117/#11151C/#171B22/#1F252F/#272D38/#2F3540
   to #22252B/#292D34/#32363E/#3D424B/#464B55/#50555F. Share the ladder across semantic surfaces,
   legacy goat2 aliases, composer, inputs and lifted data-v1 boundaries (apps/web/src/index.css:1444,
   lift-entry.css:59). Preserve ink, lift muted and placeholder ink toward #D4D7DF and #BDC2CD.
   Keep primary and muted at least 4.5:1, interactive edges at least 3:1 on adjusted surfaces.
   Strengthen decorative seams with brightness while preserving the unadjusted hairlines exactly.
   High Contrast may strengthen these further. No global filter or image changes.
4. First reproduce missing control and ignored storage in tests. Exercise rendered colors, reset,
   bounds, reload, Light/System, palette switching and high contrast. Compare real Chromium Settings
   and seeded chat captures. Check affected Vitest and Playwright suites, catalogs, recursive types,
   oxlint, ratchets, i18n, web build and entry budget, discipline and diff, then independent head review.
   One branch and one Ready PR. No cap changes, labels, waiver or merge.

## Build and evidence

- Gate D-1 on 54685d391b passed with zero P0/P1. Applied the review notes. The regular user
  bubble follows the card fill, only the bot chat user bubble uses the top rung, and syntax wells
  keep the original fill for the luminance bound in apps/web/src/lib/readableSyntaxTheme.ts:14.
  High Contrast gets a separate strong input outline.
- Red at 6e22396ddc on the unmodified renderer. The Appearance and theme boot tests had four failures
  (missing control, two ignored levels, stale Desktop color). The Chromium test measured the input
  edge at 1.45:1 at the requested first step.
- Implementation 458446ca90 keeps the slider in default dark and System resolved dark. The preference
  lives in apps/web/src/hooks/useDarkBrightness.ts. The existing appearance subscriber calls the palette
  applier for only the affected tokens. An initial shell import exceeded the frontend layer budget.
  Separating storage from paint passed scripts/check-frontend-layers.py without an allowance.
- Observed on 458446ca90 in apps/web. Vitest unit and unit-compiled (Appearance settings, boot,
  host sync, dark surfaces, CSP and catalog groups) passed 62 tests. Chromium (dark brightness,
  theme CSS, imported CSS and OS design) passed 22, including all 100 adjusted levels. Playwright
  e2e/appearance-modes.spec.ts passed both tests including the round trip from Settings to chat,
  reload and reset. Clearing storage also resets mode, so the test reselects dark before checking
  the original canvas. The control is looked up again after System changes remount it.
- NOT RUN: Native Desktop packaging and mobile builds. The only runtime change is in the shared Web renderer.
