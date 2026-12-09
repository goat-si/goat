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
  Both report only the newest input of any kind, so each new event (bracketed PolledKind) is
  reported as keyboard-or-pointer (EITHER) and ScreenPause::human_input_of_kinds makes it the
  agents' when a call span of either kind covers it. Round 1 guessed the kind from the core
  pointer; the A-Gate found that labels the Linux driver's own MPX pointer input (and Windows
  background clicks) as a key, which a live-view lease then revokes. Trade-off: a person's input
  inside an agent span is attributed to the agents (macOS keeps the per-kind split); the next
  input outside every span pauses. The monitor exists only while the engine holds it
  (ensure_input_monitor_locked, dropped on stop), as on macOS.
  - Linux: libX11 + libXss via dlopen (no build dependency), XScreenSaverQueryInfo idle. None
    when headless, on a Wayland session (XWayland idle sees only X clients), or when libX11 1.7+ /
    libXss is missing. Once per process, before any Xlib call: XInitThreads (a restarted monitor
    can overlap an old worker still inside Xlib) and a chaining XSetIOErrorHandler that returns for
    the monitor's own displays (Xlib's default handler exits the process; observed with libX11
    1.8.7) and hands every other display to the previous handler. XSetIOErrorExitHandler marks the
    source lost so the thread stops; a lost display's flag is leaked, never freed under Xlib. The
    handler stays installed (it chains, so other displays behave as before). xcb was considered
    (no exit on server loss) but libxcb-screensaver is often not installed where libXss is.
  - Windows: GetLastInputInfo with GetTickCount (32-bit wrap); windows-sys 0.61 features added to
    goat2-host-cua only.
  - A worker whose 5 s start was given up on finds its rendezvous ready message refused and closes
    the source without polling.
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

## Review round 1 (Codex xai/grok-4.7 xhigh, A-Gate and C-Gate on bbdba7bf7e): BLOCK, fixed

- A P1: kind guessed from the core pointer mislabels the driver's own pointer input -> either-kind
  events (above); lease test added in leases.rs.
- C P1: two threads in libX11 without XInitThreads -> XInitThreads once; refused-ready worker exits.
- P2: lost flag freed while Xlib held it -> leaked; hovered "unknown" kept category confirmed ->
  unverifiable; guards card wrote a click-time snapshot -> page merges the saved patch into the
  latest live settings; workflows.md now names hovered "unknown".
- P3: docs/parity/computer-use-engine.md no longer says app hover is refused. Kept: the
  linux_x11_session rule (requiring XDG_SESSION_TYPE=x11 would turn off startx/Xvfb sessions that
  never set it); the unused "Keep typed text" string in apps/web/src/v1 is a v1 lift and stays.

