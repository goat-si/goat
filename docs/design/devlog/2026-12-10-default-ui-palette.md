# Default UI palette

Working tree based on goat2 at 31e6027c7774 (2026-12-10). The requested light and dark toolbar, sidebar, canvas, text, muted text, attention and danger colors are listed in DESIGN.md sections 2.1 and 2.2.

[Decision Log]

- Purpose and intent — Use the supplied palette across the desktop renderer, web and native mobile default themes.
- Existing implementation and constraints — The shell uses CSS roles, the lifted chat has scoped CSS, and the mobile runtime reads generated variables with platform-specific frame overrides.
- Alternatives considered — A selectable custom theme would require each user to activate it. Per-component literals would leave isolated previews and native controls out of sync.
- Selected approach — Keep the shell's role names, reference them from scoped chat CSS and update the shared defaults that feed mobile, Settings previews and embedded visualizations. Use the default toolbar and drawer roles on both native platforms.
- Reason — Existing theme selection, high contrast and system appearance can continue to use their own entry points. Fleet health, syntax and provider identifiers retain their semantic hues.
- Trade-offs and impact — The shell and shared TypeScript palette are consumed by different runtimes. The Appearance browser test checks all seven shell roles and the mobile suite checks generated and runtime colors. The light danger surface is tinted to keep the supplied red readable.

## Verification

- Web production build completed. The targeted web unit suites passed 92 tests. The Agent timeline and right-panel browser suites passed 31 tests with the browser locale set to English for their text assertions.
- The Appearance end-to-end test passed against the production build, covering explicit light and dark and system appearance across bot home, threads and settings. Sampled pixels from the toolbar, sidebar and canvas matched all six requested surface colors.
- Seven mobile theme suites passed 53 tests. The Uniwind generator's check mode matched the generated files in the working tree.
- NOT RUN: packaged Electron, Android and iOS application launches on devices.
