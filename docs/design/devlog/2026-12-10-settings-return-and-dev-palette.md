# Settings return button and desktop palette

Based on the local shell alignment change at 12212f091 and the default palette changes based on 31e6027c7.

The settings return row inherited a raised top highlight and a contact shadow from the tactile surface treatment. Reuse the existing web shell button for hover and keyboard focus. A transparent background and one neutral border distinguish the action from the sidebar at rest. Preserve its arrow, Esc hint and 30 px height.

The Dev checkout now includes the default palette described in [the palette entry](2026-12-10-default-ui-palette.md) alongside its native titlebar geometry. The two changes intersect in `apps/web/src/app.css` and `apps/desktop/src/window/DesktopWindowAppearance.ts`.

Verification: web production build, 19 shell and settings unit tests, and the appearance and shell-controls browser tests passed. Checked all seven theme roles in light and dark, the return button's computed shadow and focus outline, and cropped renders of both resting states.

NOT RUN: macOS, Linux, iOS and Android application launches in this integration.
