# Track 6B: app.hover, cross-OS human-input monitor, strict input guards toggle

Branch goat2_track6b-cua-hover-guards from origin/goat2 fa78adffd9. Lane on cc-03 (Linux).

## Decisions

- **app.hover rides the window move_cursor of goat-cu cua-driver 0.73.1-goat.9** (pin.rs,
  commit f03270e). Read at that commit: a window-targeted move_cursor never moves the person's
  pointer on any OS. macOS also delivers a pointer-free hover (AXShowAlternateUI, an Electron page
  through webContents.sendInputEvent, a Chromium page through its browser pointer) and Linux does on
  Hyprland (its own Cua input seat); both report hover_delivered / hover_route. Windows'
  move_cursor has no window hover route (overlay only, no hover_delivered). A desktop-scope
  move_cursor would move the person's pointer, so it is not used.
- The host (crates/goat2-host-cua/src/cua/engine/hover.rs) answers a receipt only for a delivered
  hover (result hovered: true, hoverRoute: a safe snake_case token), hovered: "unknown" with effect
  Unknown when the driver could not tell, and otherwise a Tier 2 RefusedResult
  refusalCode hover_not_delivered (code unsupported, nothing sent to the app). An overlay-only move
  is never a hover: goat-cu's own Linux note records agents clicking without the hover they needed.
  Windows refuses before dispatch (still stale_reference when unbound).
- The cell (prelude.js) drops the app refusal; app.hover(target, { throwOnRefusal }) implicitly
  observes like click and adds hovered / hoverRoute to Done. MCP catalog (App and core TargetBase
  lines) and skills (errors.md, workflows.md) say what it does and when it refuses.
- **InputMonitor on Linux and Windows** (crates/goat2-host-cua/src/cua/human_input/any_input.rs).
  Both report only the newest input of any kind, so [AnyInputPoll] reuses the bracketed
  PolledKind and names the kind from the pointer (moved or a button held: pointer, else keyboard).
  The monitor exists only while the engine holds it (ensure_input_monitor_locked, dropped on stop),
  as on macOS.
  - Linux: libX11 + libXss via dlopen (no build dependency), XScreenSaverQueryInfo idle and
    XQueryPointer. None when headless, on a Wayland session (XWayland idle sees only X clients),
    or when libX11 1.7+ / libXss is missing. Xlib's default I/O error handler exits the process
    (observed with libX11 1.8.7), so a chaining XSetIOErrorHandler returns for the monitor's own
    displays and hands every other display to the previous handler, and XSetIOErrorExitHandler marks
    the source lost so the thread stops. xcb was considered (no exit on server loss) but
    libxcb-screensaver is often not installed where libXss is.
  - Windows: GetLastInputInfo with GetTickCount (32-bit wrap), GetCursorPos, GetAsyncKeyState for
    the five mouse buttons; windows-sys 0.61 features added to goat2-host-cua only.
- **cuaStrictInputGuards toggle** in its own card (apps/web/src/settings/ComputerUseInputGuardsCard.tsx),
  mounted after the Cursor card; RemoteLiveAccessCard and the computer_use_disabled copy are
  untouched. Title and description reuse the mobile wording in all nine catalogs.
- **Honest mobile default.** session.ts already projected cuaStrictInputGuards ?? true (today's
  part6a4-6b1 entry). What was left: the v1 contract decoded a missing key as false (now true, as
  the host) and mobile showed a "Keep typed text" row writing computerUseKeepTypedText, which no
  GOAT 2 host setting reads; the row, its component and the v1 contract field and access entry are
  gone (scripts/v1-lift.d/contracts.txt records both adapted files).

## Verification (cc-03, Linux x86_64)

- Red first: host hover tests failed on the old routing (an overlay-only move came back Started);
  the contract default test, the mobile "no Keep typed text" test and the page "guards card" test
  each failed before their change.
- cargo test -p goat2-host-cua -p goat2-screen-cell -p goat2-host-mcp-catalog -p goat2-host-skills
  -p goat2-host-screen; cargo clippy (those crates) --all-targets -D warnings; cargo fmt --all
  --check; cargo check --workspace --all-targets.
- Live X11 under Xvfb + xdotool (ignored tests, run by hand): a pointer move and a key reported once
  each, nothing after drop (3 runs); killing the X server stops the monitor and the process lives.
- Windows module: cargo check and clippy -D warnings for x86_64-pc-windows-msvc in a scratch crate
  holding only that module and windows-sys (the full crate cannot cross-build here: ring needs the
  Windows SDK headers).
- pnpm typecheck in apps/web, apps/mobile, packages/v1/contracts, packages/v1/client-runtime;
  vitest for the web settings, mobile settings screen and v1 contracts (1108); Playwright
  e2e/computer-use-input-guards.spec.ts (Light and Dark, screenshots); pnpm check:i18n;
  pnpm check:ratchets; python3 scripts/v1-lift.py --check; node scripts/check-discipline.ts.

NOT RUN: Windows runtime of the input monitor and of the hover refusal (no Windows machine here;
lidge cross-check on the PR).
NOT RUN: macOS hover against a real app (AX alternate UI / Electron) and macOS build of these crates.
NOT RUN: Mobile Hermes simulator screenshot (apps/mobile changed; needs the Mac).

