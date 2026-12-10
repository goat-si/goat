# Settings and Threads sidebar alignment

Base: a80d61ec6. Screenshots of the two sidebar headers exposed different row order, edge padding, control heights, label positions and resting surfaces.

[Decision Log]

- Purpose and intent — Keep the search field, leading icons and primary action in place when switching between Settings and Threads.
- Constraints — Settings searches routes; Threads searches conversations and retains project and activity controls. The Settings frame contributes a one-pixel top and left border.
- Alternatives — Independent per-screen offsets or shared presentation with each screen keeping its navigation handlers.
- Choice — Share row styles in `apps/web/src/app.css`; order both components as search, primary action, then content. Use a flat action and quiet shortcut hint. The Korean return label puts the verb first so the action stays readable beside a long destination name.
- Reason — A shared row fixes the measured offset and keeps the search behavior, keyboard handling, accessible names and actions specific to each screen.
- Impact — The sidebar header now uses an 8px outer gutter, 32px rows and 4px between rows. The design gallery exposes both real scenes.

Verification: compared both rows at 236px and 168px sidebar widths with Playwright. The search input, action and leading icon retained their positions after opening Settings from Threads. Appearance tests exercised dark and light themes. Settings and thread sidebar unit tests passed.

NOT RUN: native macOS and Linux windows.
