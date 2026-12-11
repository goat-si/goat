# Perf-R6c: predictive local echo for terminals on other machines

Lane: Wave 4 Perf Batch A, item PR-055. Base: `origin/goat2` @ `d05302a5ce3`. Follows the IME blur reset (#5317).

## Problem

Typing into a terminal that runs on another machine waits a full round trip for every character: each key goes out
to the host and its echo comes back through the mesh before the cell is drawn. At 100 to 300 ms that makes the shell
feel sticky, while the same keys in a local terminal echo in a few milliseconds.

## Change

`packages/goat2-client/src/terminalPredictiveEcho.ts` (pure, no DOM) decides what to draw ahead of the echo:

- Round trip: an EWMA (weight 1/8) of keystroke-to-echo times, sampled only from echoes that matched a typed key.
  Predictions turn on above 60 ms and off below 30 ms, so a round trip near one bound does not flicker them.
- Trust: a key is drawn ahead only after an earlier key since the last control key was echoed back. A line that does
  not echo (a password prompt) never confirms, so nothing typed there is ever drawn.
- Only plain printable ASCII typed one key at a time is predicted. Enter, Backspace, arrows, other control and escape
  sequences, pastes, non-ASCII text and IME commits all end the epoch and drop what is drawn.
- Output that does not echo the oldest pending key, or an echo overdue by max(1 s, 4 x round trip), drops every
  prediction and the epoch's trust.

`apps/web/src/terminal/ghostty/surface.ts` (option `predictiveEcho`):

- Typed keys (keydown encodings, textarea input, composition commits) pass through `sendTyped`, and every output
  write feeds the predictor.
- Confirmed predictions are drawn dimmed (60 % foreground) in a `goat-ghostty-prediction` layer over the cursor cell,
  in the terminal's font, and follow the cursor like the IME preedit. They are never written into the terminal state.
- IME safety: `compositionstart` resets the predictor and hides the layer, nothing is drawn while composing, and the
  commit itself resets it, so no echo is ever predicted during or right after a composition.
- The alternate screen, blocked input (MUX-3) and `resetAndWrite` reset it. A timer runs only while a prediction waits
  for its echo (0 Hz otherwise), and `dispose` clears it.

`ThreadTerminalDrawer` turns the option on for a thread on another machine (its card names a machine, or its key is
machine-scoped). Local terminals never predict. Their echo is fast anyway, so the round-trip gate would keep them off.

## Verification

- `terminalPredictiveEcho.test.ts` (12 tests): fast echo never predicts; hysteresis on above 60 ms and off only
  below 30 ms; trust per epoch; a password line is never drawn; mismatched and overdue echoes drop predictions;
  Enter, Backspace, arrows, pastes, IME commits and focus reports end the epoch; the pending limit holds. RED: module
  missing.
- `surface.test.ts` (4 new, RED on the base surface, 63/63 after): prediction drawn at the cursor and dropped once
  echoed; nothing during a composition, for its commit or the keys after it; nothing on a no-echo line even after
  the deadline; nothing for a fast echo, on the alternate screen, or without the option.
- `predictiveEcho.browser.test.ts` (real Chromium and WASM core, Light and Dark): after a 150 ms echo, "it status" is
  drawn dimmed after the echoed "g" and disappears once echoed. The screenshots are in the PR.

NOT RUN: a live remote terminal over the mesh; the drawer's remote detection is covered by type and code reading only.
