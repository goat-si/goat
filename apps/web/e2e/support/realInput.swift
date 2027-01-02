// discipline-allow: test-bloat-ratio The macOS side of realInput.ts, for the suites that drive apps/desktop, apps/web and crates/goat2-host together.
// The keys and the mouse of a person on macOS, for realInput.ts:
//   click <x> <y> | key [ControlOrMeta] [Shift] <a|k|l|0|1|2|=|/|Tab|Enter|Escape> | type <delay in ms> <text>
import ApplicationServices
import Foundation

func fail(_ why: String) -> Never {
  FileHandle.standardError.write(Data((why + "\n").utf8))
  exit(1)
}
func send(_ event: CGEvent?) {
  guard let event else { fail("the system made no event") }
  event.post(tap: .cghidEventTap)
}

// Without it the system drops every event and says nothing.
guard AXIsProcessTrusted() else { fail("the program that runs the tests needs the Accessibility permission") }
let words = Array(CommandLine.arguments.dropFirst())
let source = CGEventSource(stateID: .hidSystemState)
switch words.first {
case "click" where words.count == 3:
  guard let x = Double(words[1]), let y = Double(words[2]) else { fail("click needs two numbers") }
  let at = CGPoint(x: x, y: y)
  for type in [CGEventType.mouseMoved, .leftMouseDown, .leftMouseUp] {
    let event = CGEvent(mouseEventSource: source, mouseType: type, mouseCursorPosition: at, mouseButton: .left)
    if type != .mouseMoved { event?.setIntegerValueField(.mouseEventClickState, value: 1) }
    send(event)
    usleep(20_000)
  }
case "key" where words.count >= 2:
  let codes: [String: CGKeyCode] = ["a": 0, "/": 44, "0": 29, "=": 24, "l": 37, "k": 40, "1": 18, "2": 19, "Enter": 36, "Tab": 48, "Escape": 53]
  guard let code = codes[words[words.count - 1]] else { fail("unknown key " + words[words.count - 1]) }
  var flags: CGEventFlags = []
  if words.contains("ControlOrMeta") { flags.insert(.maskCommand) }
  if words.contains("Shift") { flags.insert(.maskShift) }
  for down in [true, false] {
    let event = CGEvent(keyboardEventSource: source, virtualKey: code, keyDown: down)
    event?.flags = flags
    send(event)
    usleep(10_000)
  }
case "type" where words.count == 3:
  guard let delay = UInt32(words[1]) else { fail("type needs a delay") }
  for letter in words[2] {
    let text = Array(String(letter).utf16)
    for down in [true, false] {
      let event = CGEvent(keyboardEventSource: source, virtualKey: 0, keyDown: down)
      event?.flags = []
      event?.keyboardSetUnicodeString(stringLength: text.count, unicodeString: text)
      send(event)
    }
    usleep(delay * 1_000)
  }
default: fail("click, key or type")
}
// The last event is lost when its program ends at once.
usleep(50_000)
