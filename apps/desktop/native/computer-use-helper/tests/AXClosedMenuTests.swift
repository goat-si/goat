import Foundation

/// A menu bar that answers from a script and records presses.
final class FakeMenu: AXClosedMenuPort {
  final class Item {
    var title: String?
    var enabled: Bool?
    var items: [Item]?
    var unreadable = false
    init(_ title: String?, enabled: Bool? = true, _ items: [Item]? = nil) {
      self.title = title
      self.enabled = enabled
      self.items = items
    }
  }

  var bar: [Item]?
  var pressAnswer = AXClosedMenuPress.done
  var active = false
  var allowed = true
  /// How many window checks still say yes; the ones after that say no.
  var windowChecks = Int.max
  /// How many title reads fit in the caller's time.
  var titleReads = Int.max
  var onPause: () -> Void = {}
  var pressed: [String] = []
  var pauses = 0

  init(_ bar: [Item]?) { self.bar = bar }

  func menuBarItems() -> [Item]? { bar }
  func submenu(of item: Item) -> AXClosedSubmenu<Item> {
    if item.unreadable { return .unreadable }
    return item.items.map { .items($0) } ?? .none
  }
  func title(of item: Item) -> String? {
    titleReads -= 1
    return item.title
  }
  func isEnabled(_ item: Item) -> Bool? { item.enabled }
  func press(_ item: Item) -> AXClosedMenuPress {
    pressed.append(item.title ?? "")
    return pressAnswer
  }
  func windowIsCurrent() -> Bool {
    windowChecks -= 1
    return windowChecks >= 0
  }
  func appIsActive() -> Bool { active }
  func mayAct() -> Bool { allowed }
  func timeIsUp() -> Bool { titleReads <= 0 }
  func pause(_ milliseconds: Int) {
    pauses += 1
    onPause()
  }
}

@main
enum AXClosedMenuTests {
  static var failed = false

  static func check(_ name: String, _ condition: Bool) {
    print(condition ? "ok   \(name)" : "FAIL \(name)")
    if !condition { failed = true }
  }

  typealias Item = FakeMenu.Item

  static func menu(_ change: (Item) -> Void = { _ in }) -> FakeMenu {
    let file = Item("File", [
      Item("New"), Item(""), Item("Save As\u{2026}"), Item("Locked", enabled: false), Item("Twin"), Item("Twin"),
      Item("Export", [Item("PDF")]),
    ])
    change(file)
    return FakeMenu([Item("Apple", [Item("Sleep")]), file])
  }

  static func run(_ path: [String], _ port: FakeMenu) -> AXClosedMenuResult { AXClosedMenu.press(path, on: port) }

  static func main() {
    let plain = menu()
    check("an enabled item is pressed", run(["File", "New"], plain).status == .pressed && plain.pressed == ["New"])
    let nested = menu()
    check("so is one in a submenu", run(["File", "Export", "PDF"], nested).status == .pressed && nested.pressed == ["PDF"])
    let dots = menu()
    check("three periods match an ellipsis", run(["File", "Save As..."], dots).status == .pressed)

    func untouched(_ name: String, _ path: [String], _ reason: String, _ port: FakeMenu) {
      let result = run(path, port)
      check(name, result == .handoff(reason) && port.pressed.isEmpty)
      check("\(name): says it did not act", result.toDictionary()["acted"] as? Bool == false)
    }
    untouched("a menu bar title alone would open its menu", ["File"], "path_not_supported", menu())
    untouched("the Apple menu is left to the driver", ["Apple", "Sleep"], "path_not_supported", menu())
    untouched("a missing item", ["File", "Close"], "not_found", menu())
    untouched("a title in another case", ["File", "new"], "not_found", menu())
    untouched("two items with one title", ["File", "Twin"], "ambiguous", menu())
    untouched("a path that stops at a submenu", ["File", "Export"], "not_found", menu())
    untouched("a path below a plain item", ["File", "New", "X"], "not_found", menu())
    let blocked = menu()
    blocked.allowed = false
    untouched("secure input or a locked screen", ["File", "New"], "input_blocked", blocked)
    let otherWindow = menu()
    otherWindow.windowChecks = 0
    untouched("another window is in front", ["File", "New"], "window_not_current", otherWindow)
    let changedWindow = menu()
    changedWindow.windowChecks = 1
    untouched("the window changed before the press", ["File", "New"], "window_not_current", changedWindow)
    untouched("a menu bar that cannot be read", ["File", "New"], "unreadable", FakeMenu(nil))
    untouched("a title that cannot be read", ["File", "New"], "unreadable", menu { $0.items?[5].title = nil })
    untouched("an unknown enabled state", ["File", "New"], "unreadable", menu { $0.items?[0].enabled = nil })
    untouched("a submenu that cannot be read", ["File", "Export", "PDF"], "unreadable", menu { $0.items?[6].unreadable = true })
    let slow = menu()
    slow.titleReads = 3
    untouched("a caller out of time", ["File", "New"], "timed_out", slow)

    let locked = menu()
    let refused = run(["File", "Locked"], locked)
    check("a disabled item is not pressed", refused.status == .disabled && locked.pressed.isEmpty)
    check("behind another app it is read once", locked.pauses == 0 && !refused.appActive)
    let parent = menu { $0.items?[6].enabled = false }
    check("nor is one in a disabled submenu", run(["File", "Export", "PDF"], parent).status == .disabled && parent.pressed.isEmpty)
    let front = menu()
    front.active = true
    let frontRefused = run(["File", "Locked"], front)
    check("in front it is read twice", frontRefused.status == .disabled && frontRefused.appActive && front.pauses == 1)
    let woke = menu()
    woke.active = true
    woke.onPause = { woke.bar?[1].items?[3].enabled = true }
    check("an item its app enables meanwhile is pressed", run(["File", "Locked"], woke).status == .pressed && woke.pressed == ["Locked"])

    let silent = menu()
    silent.pressAnswer = .unknown
    let unsure = run(["File", "New"], silent)
    check("a press without an answer may have acted", unsure.status == .unverifiable && unsure.toDictionary()["acted"] as? Bool == true)
    let noPress = menu()
    noPress.pressAnswer = .notSent
    check("an item that takes no press is handed back", run(["File", "New"], noPress) == .handoff("action_unsupported"))

    let hangul = "\u{BD99}\u{C5EC}\u{B123}\u{AE30}"
    check("composed and decomposed titles are one title", AXClosedMenu.matches(hangul.decomposedStringWithCanonicalMapping, hangul))
    check("spaces around a title do not count", AXClosedMenu.matches(" Paste ", "Paste"))
    // The host checks the wanted text against its paste rule, so nothing may be forgiven in it here.
    check("extra characters in the wanted text do", !AXClosedMenu.matches("Paste", "Paste\u{200B}") && !AXClosedMenu.matches("Paste", "Paste\u{85}"))
    check("an empty title matches nothing", !AXClosedMenu.matches(" ", ""))
    exit(failed ? 1 : 0)
  }
}
