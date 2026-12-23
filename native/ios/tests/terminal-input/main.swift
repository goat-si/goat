// Runs with the Command Line Tools alone (no Xcode, no simulator):
//   apps/mobile/modules/goat-terminal/scripts/test-ios-input-mirror.sh
import Foundation

private var failures = 0

private func expect(_ actual: String, _ expected: String, _ name: String, line: Int = #line) {
  if actual != expected {
    failures += 1
    let shown = { (value: String) in value.unicodeScalars.map { $0 == "\u{7F}" ? "<DEL>" : String($0) }.joined() }
    print("FAIL \(name) (line \(line)): got \(shown(actual)), expected \(shown(expected))")
  }
}

private let del = TerminalTextInputMirror.delete

/// The bytes the PTY receives while the field moves through `states`, keeping context like the view does.
private func typed(_ states: [String], marked: Set<Int> = []) -> String {
  var mirror = TerminalTextInputMirror()
  var output = ""
  for (index, state) in states.enumerated() {
    output += mirror.update(to: state)
    if !marked.contains(index), let kept = TerminalTextInputMirror.retainedContext(of: state) {
      mirror.reset(to: kept)
    }
  }
  return output
}

// Korean (iOS 2-set keyboard): the keyboard rewrites the syllable it inserted last.
expect(typed(["ㅎ", "하", "한"]), "ㅎ" + del + "하" + del + "한", "korean syllable builds in place")
// 한 + ㅏ moves the final consonant into a new syllable: 하나.
expect(typed(["ㅎ", "하", "한", "하나"]), "ㅎ" + del + "하" + del + "한" + del + "하나", "final consonant moves on")
// After 하나 the field keeps only 나, which is all the keyboard needs to make 낙, then 나가.
expect(
  typed(["ㅎ", "하", "한", "하나", "낙", "나가"]),
  "ㅎ" + del + "하" + del + "한" + del + "하나" + del + "낙" + del + "나가",
  "context is the last syllable"
)
// Backspace inside a syllable removes one jamo: 한 -> 하.
expect(typed(["한", "하"]), "한" + del + "하", "backspace decomposes the syllable")
expect(typed(["a", ""]), "a" + del, "backspace on ASCII")

// Japanese: marked kana are revised, then converted to kanji on commit.
expect(
  typed(["に", "にほ", "にほん", "日本"], marked: [0, 1, 2]),
  "に" + "ほ" + "ん" + String(repeating: del, count: 3) + "日本",
  "kana convert to kanji"
)

// Plain ASCII typing sends each key once.
expect(typed(["l", "ls"]), "ls", "ascii")
expect(typed(["l", "ls", "s "]), "ls ", "ascii with context trimmed")

// Scalars, not UTF-16 units: a scalar outside the BMP is one DEL.
var emoji = TerminalTextInputMirror()
_ = emoji.update(to: "😀")
expect(emoji.update(to: ""), del, "one DEL per scalar")

// Reset discards the context without sending anything.
var reset = TerminalTextInputMirror()
_ = reset.update(to: "ㅎ")
reset.reset()
expect(reset.update(to: "ㅏ"), "ㅏ", "reset drops the old context")

if TerminalTextInputMirror.retainedContext(of: "한") != nil { failures += 1; print("FAIL single character is kept as is") }
if TerminalTextInputMirror.retainedContext(of: "하나") != "나" { failures += 1; print("FAIL keeps the last character") }

// Surface visibility: Ghostty hears each real change once, and a new surface always hears the current state.
private func expectReport(_ actual: Bool?, _ expected: Bool?, _ name: String, line: Int = #line) {
  if actual != expected {
    failures += 1
    print("FAIL \(name) (line \(line)): got \(String(describing: actual)), expected \(String(describing: expected))")
  }
}

var surface = TerminalSurfaceVisibilityTracker()
expectReport(surface.apply { $0.appInBackground = false }, false, "off the window until it moves to one")
expectReport(surface.apply { $0.inWindow = true }, true, "on the window shows")
expectReport(surface.apply { $0.inWindow = true }, nil, "the same state reports nothing")
expectReport(surface.apply { $0.appInBackground = true }, false, "background occludes")
expectReport(surface.apply { $0.inWindow = false }, nil, "leaving the window while backgrounded changes nothing")
expectReport(surface.apply { $0.appInBackground = false }, nil, "foreground off the window stays occluded")
expectReport(surface.apply { $0.inWindow = true }, true, "a covering route closing shows it again")
expectReport(surface.apply { $0.hidden = true }, false, "hidden occludes")
expectReport(surface.apply { $0.hidden = false }, true, "unhidden shows")
if !surface.surfaceCreated() { failures += 1; print("FAIL a new surface hears the current visibility") }
expectReport(surface.apply { $0.inWindow = true }, nil, "a new surface already heard it")

// Hardware keys: the bytes a key press sends to the PTY (xterm-compatible).
private let esc = "\u{1B}"
private func key(_ key: TerminalHardwareKey, _ modifiers: TerminalHardwareKeyModifiers = []) -> String {
  TerminalHardwareKeyMap.sequence(for: key, modifiers: modifiers) ?? "<nil>"
}

// Existing mappings stay as they were.
expect(key(.escape), esc, "escape")
expect(key(.upArrow), esc + "[A", "up arrow")
expect(key(.leftArrow), esc + "[D", "left arrow")
expect(key(.tab), "\t", "tab")
expect(key(.tab, .shift), esc + "[Z", "shift tab is back tab")
expect(key(.character("c"), .control), "\u{03}", "ctrl c")
expect(key(.character("C"), [.control, .shift]), "\u{03}", "ctrl shift c")
expect(key(.character("["), .control), esc, "ctrl [ is escape")
expect(key(.character("?"), .control), del, "ctrl ? is DEL")
expect(key(.character("a")), "<nil>", "a plain character is left to the text field")
for character in TerminalHardwareKeyMap.controlInputs
where TerminalHardwareKeyMap.sequence(for: .character(String(character)), modifiers: .control) == nil {
  failures += 1
  print("FAIL registered control input \(character) sends nothing")
}

// Navigation and editing keys.
expect(key(.forwardDelete), esc + "[3~", "forward delete")
expect(key(.home), esc + "[H", "home")
expect(key(.end), esc + "[F", "end")
expect(key(.pageUp), esc + "[5~", "page up")
expect(key(.pageDown), esc + "[6~", "page down")

// Option (Alt) is Meta: it sends ESC before the character.
expect(key(.character("b"), .alternate), esc + "b", "alt b (word back)")
expect(key(.character("f"), .alternate), esc + "f", "alt f (word forward)")
expect(key(.character("."), .alternate), esc + ".", "alt . (last argument)")
expect(key(.character("1"), .alternate), esc + "1", "alt digit")
expect(key(.character("b"), [.alternate, .shift]), esc + "B", "alt shift b is ESC B")
expect(key(.character("x"), [.alternate, .control]), esc + "\u{18}", "ctrl alt x is ESC ctrl x")
for character in TerminalHardwareKeyMap.metaInputs {
  expect(key(.character(String(character)), .alternate), esc + String(character), "registered meta input \(character)")
}
for character in TerminalHardwareKeyMap.metaShiftInputs {
  expect(
    key(.character(String(character)), [.alternate, .shift]),
    esc + String(character).uppercased(),
    "registered meta shift input \(character)"
  )
}

// Registration: every chord GoatTerminalView registers sends bytes, and each mapped chord kind is registered.
private func registered(_ modifiers: TerminalHardwareKeyModifiers) -> String {
  TerminalHardwareKeyMap.characterChords.filter { $0.modifiers == modifiers }.map(\.characters).joined()
}
for chord in TerminalHardwareKeyMap.characterChords {
  for character in chord.characters
  where TerminalHardwareKeyMap.sequence(for: .character(String(character)), modifiers: chord.modifiers) == nil {
    failures += 1
    print("FAIL registered chord \(character) with modifiers \(chord.modifiers.rawValue) sends nothing")
  }
}
expect(registered(.control), TerminalHardwareKeyMap.controlInputs, "control chords are registered")
expect(registered([.control, .shift]), TerminalHardwareKeyMap.controlInputs, "control shift chords are registered")
expect(registered(.alternate), TerminalHardwareKeyMap.metaInputs, "meta chords are registered")
expect(registered([.alternate, .shift]), TerminalHardwareKeyMap.metaShiftInputs, "meta shift chords are registered")
expect(registered([.control, .alternate]), TerminalHardwareKeyMap.controlInputs, "control meta chords are registered")
expect(key(.character("w"), [.control, .alternate]), esc + "\u{17}", "ctrl alt w is ESC ctrl w")

// IME flush: commits any pending Korean/CJK composition before hardware/toolbar keys or paste
// and clears the mirror so subsequent typing never deletes across the inserted control sequence.
var flushKorean = TerminalTextInputMirror()
_ = flushKorean.update(to: "하")
expect(flushKorean.flush(currentText: "한"), del + "한", "flush emits uncommitted Korean syllable delta")
expect(flushKorean.mirrored, "", "flush clears mirror context")
expect(flushKorean.update(to: "가"), "가", "next syllable after flush sends no stray DEL")

var flushSynced = TerminalTextInputMirror()
_ = flushSynced.update(to: "나")
expect(flushSynced.flush(currentText: "나"), "", "flush on synced text sends nothing")
expect(flushSynced.update(to: "다"), "다", "typing after synced flush starts cleanly")

var flushMarked = TerminalTextInputMirror()
_ = flushMarked.update(to: "にほ")
expect(flushMarked.flush(currentText: "日本"), del + del + "日本", "flush commits marked CJK conversion")
expect(flushMarked.update(to: "a"), "a", "ASCII after marked flush starts cleanly")

// Resize convergence tracker: bounded display-link guard against dropped IOSurface frames.
private func expectAction(
  _ actual: TerminalResizeConvergenceAction,
  _ expected: TerminalResizeConvergenceAction,
  _ name: String,
  line: Int = #line
) {
  if actual != expected {
    failures += 1
    print("FAIL \(name) (line \(line)): got \(actual), expected \(expected)")
  }
}

var conv = TerminalResizeConvergenceTracker()
expectAction(
  conv.tick(now: 0, visible: true, layerPixelWidth: 100, layerPixelHeight: 100),
  .stop,
  "inactive convergence stops immediately"
)
if conv.beginResize(pixelWidth: 0, pixelHeight: 100, now: 1.0) {
  failures += 1
  print("FAIL zero-width resize must not arm convergence")
}

// Settles after minSettleSeconds (0.35s) of continuous pixel-size match.
_ = conv.beginResize(pixelWidth: 1179, pixelHeight: 1500, now: 10.0)
expectAction(
  conv.tick(now: 10.05, visible: true, layerPixelWidth: 1179, layerPixelHeight: 2000),
  .redrawAndContinue,
  "mismatch keeps redrawing"
)
expectAction(
  conv.tick(now: 10.10, visible: true, layerPixelWidth: 1179, layerPixelHeight: 1500),
  .redrawAndContinue,
  "first match starts min settle window"
)
expectAction(
  conv.tick(now: 10.30, visible: true, layerPixelWidth: 1179, layerPixelHeight: 1500),
  .redrawAndContinue,
  "match below 0.35s keeps redrawing"
)
// Brief mismatch resets the settle window.
expectAction(
  conv.tick(now: 10.35, visible: true, layerPixelWidth: 1179, layerPixelHeight: 1501),
  .redrawAndContinue,
  "late mismatch resets settle timer"
)
expectAction(
  conv.tick(now: 10.40, visible: true, layerPixelWidth: 1179, layerPixelHeight: 1500),
  .redrawAndContinue,
  "rematch restarts settle window"
)
expectAction(
  conv.tick(now: 10.76, visible: true, layerPixelWidth: 1179, layerPixelHeight: 1500),
  .redrawAndStop,
  "continuous match >= 0.35s finishes with final redraw"
)
if conv.isActive {
  failures += 1
  print("FAIL convergence should be inactive after redrawAndStop")
}

// Bounded by maxDeadlineSeconds (1.0s) even if layer never matches or size changes mid-animation.
_ = conv.beginResize(pixelWidth: 800, pixelHeight: 600, now: 20.0)
_ = conv.beginResize(pixelWidth: 800, pixelHeight: 600, now: 20.8)
_ = conv.beginResize(pixelWidth: 810, pixelHeight: 600, now: 20.9)
expectAction(
  conv.tick(now: 20.95, visible: true, layerPixelWidth: 700, layerPixelHeight: 600),
  .redrawAndContinue,
  "still active before 1.0s deadline"
)
expectAction(
  conv.tick(now: 21.01, visible: true, layerPixelWidth: 700, layerPixelHeight: 600),
  .redrawAndStop,
  "stops strictly at 1.0s max deadline from burst start even after changed size"
)

// Occlusion/background pauses immediately (0 background Metal work) and resumes cleanly on foreground.
_ = conv.beginResize(pixelWidth: 900, pixelHeight: 1200, now: 30.0)
expectAction(
  conv.tick(now: 30.05, visible: false, layerPixelWidth: 900, layerPixelHeight: 1200),
  .pause,
  "occluded or backgrounded surface pauses immediately"
)
if !conv.isPausedForOcclusion || !conv.isActive {
  failures += 1
  print("FAIL paused convergence should stay armed until visibility returns")
}
if !conv.resumeAfterOcclusion(now: 40.0) {
  failures += 1
  print("FAIL resumeAfterOcclusion should restart armed convergence")
}
expectAction(
  conv.tick(now: 40.02, visible: true, layerPixelWidth: 900, layerPixelHeight: 1200),
  .redrawAndContinue,
  "resumed convergence starts fresh settle window"
)
expectAction(
  conv.tick(now: 40.40, visible: true, layerPixelWidth: 900, layerPixelHeight: 1200),
  .redrawAndStop,
  "resumed convergence settles after 0.35s"
)

// Cancel tears down immediately.
_ = conv.beginResize(pixelWidth: 900, pixelHeight: 1200, now: 50.0)
conv.cancel()
expectAction(
  conv.tick(now: 50.05, visible: true, layerPixelWidth: 100, layerPixelHeight: 100),
  .stop,
  "cancelled convergence stops immediately"
)

if failures > 0 {
  print("\(failures) failure(s)")
  exit(1)
}
print("TerminalTextInputMirror, TerminalSurfaceVisibility, TerminalHardwareKeyMap and TerminalResizeConvergence: all checks passed")
