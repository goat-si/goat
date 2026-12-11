# Mobile terminal: Alt/Meta, Forward Delete, Home/End and PageUp/PageDown hardware keys (iOS)

## Problem
Baseline: `origin/goat2` at `bb25a0a15b`. With a hardware keyboard on iPad or iPhone, `GoatTerminalView`
(`apps/mobile/modules/goat-terminal/ios/GoatTerminalView.swift`) sent bytes only for Escape, the arrows, Tab and
Shift+Tab, and Control chords. Option+letter (readline word motion such as Alt+B, Alt+F, Alt+.), Forward Delete,
Home/End and PageUp/PageDown reached the PTY as nothing. The mapping lived inside UIKit code, so the host test
harness could not reach it.

## Change
- New pure Foundation file `apps/mobile/modules/goat-terminal/ios/TerminalHardwareKeyMap.swift` holds the byte
  mapping (`TerminalHardwareKey`, `TerminalHardwareKeyModifiers`, `TerminalHardwareKeyMap.sequence`) and the
  registered character lists. Existing mappings moved over unchanged.
- New xterm sequences: Forward Delete `ESC [3~`, Home `ESC [H`, End `ESC [F`, PageUp `ESC [5~`, PageDown `ESC [6~`.
  Option is Meta ("meta sends escape"): Option+char sends `ESC` + char, Option+Shift+letter sends `ESC` + uppercase
  letter, and Control+Option sends `ESC` + the control byte.
- `GoatTerminalView` registers the new key commands (navigation keys unmodified; Option with letters, digits and the
  unshifted punctuation keys listed in `TerminalHardwareKeyMap.metaInputs`; Option+Shift with letters) and translates
  UIKit inputs into `TerminalHardwareKey`. Command chords stay with the system (copy, paste, app switching).
- Trade-off: with the terminal focused, Option+letter no longer types the keyboard layout's special characters.
- `scripts/test-ios-input-mirror.sh` compiles the new file; the podspec's `ios/**/*.swift` glob already picks it up.

## Proof
- RED (extracted map with today's behavior, new tests):
  `bash apps/mobile/modules/goat-terminal/scripts/test-ios-input-mirror.sh` failed to compile:
  `type 'TerminalHardwareKey' has no member 'forwardDelete'` (likewise `home, end, pageUp, pageDown`) and
  `type 'TerminalHardwareKeyMap' has no member 'metaInputs'` / `'metaShiftInputs'`. With those lines stripped, the
  Alt checks failed (`FAIL alt b (word back): got <nil>`, alt f, alt ., alt digit, alt shift b, ctrl alt x;
  6 failures) while every existing mapping passed.
- GREEN: the same script prints `TerminalTextInputMirror, TerminalSurfaceVisibility and TerminalHardwareKeyMap: all
  checks passed`.
- Gates: `pnpm --filter @goat/mobile typecheck` exit 0; `pnpm check:ratchets` exit 0;
  `node scripts/check-discipline.ts origin/goat2 HEAD` prints `discipline: 0 finding(s)`.

- Review round 1 (independent): PASS, 0 P0/P1. Its P2 that Control+Option was mapped but never registered is fixed:
  `TerminalHardwareKeyMap.characterChords` lists every character chord the view registers (Control, Control+Shift,
  Option, Option+Shift, Control+Option), `GoatTerminalView` registers from it, and the harness checks that every
  registered chord sends bytes and that each chord kind is registered (that check failed to compile before the list
  existed). Fix-forward P2s: Home/End always send the normal cursor-mode sequences (`ESC [H`/`ESC [F`), not the
  `ESC O H`/`ESC O F` an application in cursor-key mode expects; Option chords take priority over keyboard-layout
  Option characters (accented letters) while the terminal has focus, with no setting to choose.
- The UIKit encoder (`TerminalHardwareKeyEncoder`) was typechecked with
  `swiftc -typecheck -target <arch>-apple-ios16.1-macabi` against the macOS SDK's iOSSupport UIKit, together with
  `TerminalHardwareKeyMap.swift`: no errors.

NOT RUN: an Xcode or EAS build of the whole module (no reachable lane machine has full Xcode; the rest of
`GoatTerminalView.swift` is unchanged).
NOT RUN: hardware keyboard presses on an iPad or iOS Simulator.
