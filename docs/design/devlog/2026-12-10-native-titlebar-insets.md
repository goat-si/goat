# Native titlebar insets

Windows Nightly `8ef9465c21c3` reserved 52 CSS pixels for macOS traffic lights and placed the bot panel toggle under the native close button. The fix is based on `31e6027c7`.

## Decision log

- Keep the existing Electron titlebar and GOAT controls. A fixed Windows button width would drift with zoom and would not account for controls on the left.
- Enable Window Controls Overlay geometry on macOS as well. Use the available rectangle for both edges, and read it again on geometry and viewport changes. Browser previews still draw their own traffic lights.
- Share the leading position with sidebar sizing. The trailing inset belongs to the header at the outer window edge. A narrow panel rendered in a separate portal starts below the native caption.

## Verification

The regression test failed on the original top bar. The focused web tests, workspace typecheck, i18n, ratchets, web build and desktop build passed. Windows Electron 45.5 rendered the built web app with the desktop preload and an isolated offline profile. At a 1920px viewport, native controls began at x=1783, bot actions ended at x=1763, and the sidebar toggle began at x=16. Restored, maximized, dark, light and zoomed (80% and 125%) layouts were checked. Opening the inline thread panel moved the inset to its tab bar. At a 790px window width, the panel sheet began below the 40px native caption.

NOT RUN: native macOS and Linux windows. Regression tests simulated their caption geometry. The full web test suite and a signed installer build were outside this local UI verification.
