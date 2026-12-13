# Part 90 Wave 90-A: screen tool gating, screen capture switch, macOS 27 control pane

Base: `origin/goat2` @ `441baf2c35c3`. PRD: goat2-design `prd-src/part90/` (index §4.2 Wave 90-A, 01 §3, 02 §1 and §5).

## What landed

- **G-02, 0 B screen tool gating.** `McpHost::screen_tools_enabled` (async, default true) and
  `describe::Switches::screen_tools`. The host answers true when computer use, agent browser access or
  agent device access (globally or for any project, with device support on) is on. When all three are
  off, `goat_screen_run` leaves `tools/list` and `screen.run` disappears from every
  `goat_describe` view (entries, query search, resource listing, full listing). A direct call keeps
  its per-surface refusal (`computer_use_disabled`, `browser_disabled`, `device_access_disabled`).
  Like other listing switches, tools/list is read when the agent lists tools.
- **G-01, `enableComputerScreenCapture`.** `HostSettings` field, default true and left out of the JSON
  while true (settings wire bytes +0; `wire_budget` config-cold-open sits 10 B under its ceiling). A
  person-only key in `UpdateSettings`, the settings registry and MCP schema, blocked from phones in
  `phone_policy`. `CuaAppEngine::observe(.., capture = true)` (screenshot, cached zoom, ephemeral
  final screenshot) refuses `screen_capture_disabled` NotSent before any window lookup or driver call;
  accessibility reads keep working. Web: Settings > Computer use gains a Screen capture switch (the
  input guards card now takes the setting key), 9 locales.
- **G-08, macOS 27 control pane.** `MacosTccPaneKind` in `goat2-host-cua` permissions: macOS 26 and
  earlier "Accessibility"; 27.0-27.2 "Device Control and Data Access" (same `Privacy_Accessibility`
  link); 27.3+ "System & App Protection Override", opening Privacy & Security itself because Apple
  moved `AXUIElement` app control there and the old anchor lands on the assistive-only list (Apple
  developer news "Updates to Device Control and Data Access, and Full Disk Access in macOS",
  2026-11-16). The version comes from the public `kern.osproductversion` sysctl. The desktop permission
  link uses Electron's `process.getSystemVersion()` for the same split.

## Invariants

- `crates/goat2-host-core/src/`: +4 / -4 production lines. Applying the new `UpdateSettings` field needs
  two lines in `execute_8_9_14.rs`; two equivalent one-line simplifications pay for them
  (`card(..).is_none()` and `is_undo == turn.is_some()`).
- `apps/mobile/`: untouched. No private SkyLight / CGS / SLPS symbols: the only new OS call is
  `sysctlbyname` (libc).
- No overlap with Part 4-02 §2.7-2.9 (browser actuation guards).

## Deferred from Wave 90-A, with reasons

- G-06 live Chrome extension status: needs a new client command whose handler lives in host-core.
- `<= 32` UTF-16 echo-paced typing and AX refcount release: typing runs inside the native driver.
- G-11 `phone_batch` and its sub-items: a new screen-cell batch RPC, and no `uiautomation_busy` or
  ResolverActivity code path exists in `goat2-phone` / `goat2-host-device` yet.
- `ControlMediaStreamHub` binary media: Wave 90-B; without its route it would ship unwired.

## Reviews (C-Gate, round 1 on `95ceb21ffb98`)

- Security (claude-opus-5-5): FAIL on one P1. Local switches alone would hide goat_screen_run on a host
  whose agent can still drive a bound peer through `screen.app/tab/phone({ host })`. Fixed: a fleet with
  more than this machine keeps the tool listed. Pixel paths, person-only/phone boundaries and the
  host-core rewrites checked clean.
- Contracts (grok-4.7): FAIL on registry count tests (54/33 -> 55/34) and two HostSettings parity
  fixtures that left the new field at its skipped default. Fixed.
- Follow-ups (P2/P3, fix forward): tools/list is fixed per MCP session (no `tools/list_changed` when a
  switch turns on mid-session); the screen-code guide in host-core turn prep still follows the static
  registry, so with every surface off the guide text remains (changing it needs host-core lines);
  person live preview frames still capture pixels for person-facing views (never the model).

## Verification

Recorded in the PR description for the exact head.
