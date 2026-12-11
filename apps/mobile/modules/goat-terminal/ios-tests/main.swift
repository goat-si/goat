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

if failures > 0 {
  print("\(failures) failure(s)")
  exit(1)
}
print("TerminalTextInputMirror and TerminalSurfaceVisibility: all checks passed")
