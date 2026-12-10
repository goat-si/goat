# Rail icon feedback

Base revision `def37a42ed3c1632db5c97104cb2d8b177e4a346`. The workspace navigation combines exported Paper SVGs, bot portraits, and account, host-pressure and update controls in the same rail.

[Decision Log]

- Purpose and intent — Show which icon is under the pointer, including the selected destination, without changing navigation or drag targets.
- Existing implementation and constraints — The common rail selector set stroke on the outer SVG. Paper assigns foreground tokens directly to its paths, which take precedence. Footer controls used their own hover classes. The pressure indicator and colored bots carry meaning through their palettes.
- Alternatives considered — Editing every generated path would need repeating after a Paper refresh. Recoloring all SVG descendants would alter eyes, warning colors and status markers.
- Selected approach — Reuse the rail interaction attribute, rebind the muted ink token on monochrome icons, and apply theme-specific brightness to the artwork for hover, press and keyboard focus. The selected button retains its existing background. Disabled controls exclude the interactive treatment.
- Effects — The change uses CSS, introduces no pointer listeners or layout shifts, and leaves reorder handlers and tooltips intact. Transitions respect reduced motion.

## Verification

The Chromium rail tests compare pixels inside glyph bounds in both themes. They exercise the main and pinned bots, selected Threads button, More, seven destinations, the pressure warning, update icon and Account. The disabled Activity button retains its resting treatment. Separate scenarios check pointer and keyboard reordering, account docking, persisted order and click navigation. The browser component test also checks the keyboard focus ring, glyph stroke and unclipped tooltip.

The renderer was served from the existing Vite development server. The isolated tests use the fake host. No desktop restart was needed.

The light and dark pixel checks each covered 14 enabled controls. On a 0–255 luminance scale, More changed from 107 to 34 in light mode and 157 to 244 in dark mode. Both hover scenarios and both persisted drag-order scenarios passed. The focused browser case and 29 related unit tests passed.
