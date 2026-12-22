import Foundation

/// A drop-down that answers from a script. opensOn says which action opens its menu.
final class FakeDropdown: AXDropdownPort {
  var titles: [String]
  var value: String?
  var listsWhenClosed = false
  var opensOn = "show"
  var itemPress = AXDropdownAction.done
  var takesChoice = true
  var closesAfterChoice = true
  var actionable = true
  var open = false
  var late = false
  var unreadable = false
  var log: [String] = []

  init(_ titles: [String], value: String?) {
    self.titles = titles
    self.value = value
  }

  func shownValue() -> String? { value }
  func options() -> [String]? { !unreadable && (open || listsWhenClosed) ? titles : nil }
  func menuIsOpen() -> Bool { open }
  func mayAct() -> Bool { actionable }
  func showMenu() -> AXDropdownAction {
    log.append("show")
    if opensOn == "show" { open = true }
    return .done
  }
  func press() -> AXDropdownAction {
    log.append("press")
    if opensOn == "press" { open = true }
    return .done
  }
  func pressOption(_ index: Int, title: String) -> AXDropdownAction {
    log.append("option \(index)")
    if itemPress == .done { choose(index) }
    return itemPress
  }
  func pickOption(_ index: Int, title: String) -> AXDropdownAction {
    log.append("pick \(index)")
    choose(index)
    return .done
  }
  func cancelMenu() {
    log.append("cancel")
    open = false
  }
  func pause(_ milliseconds: Int) {}
  func timeIsUp() -> Bool { late }

  private func choose(_ index: Int) {
    if takesChoice && value != nil { value = titles[index] }
    if closesAfterChoice { open = false }
  }
}

@main
enum AXDropdownSelectorTests {
  static var failed = false

  static func check(_ name: String, _ condition: Bool) {
    print(condition ? "ok   \(name)" : "FAIL \(name)")
    if !condition { failed = true }
  }

  static func main() {
    typealias S = AXDropdownSelector
    check("exact wins over a longer title", S.pick("Red", .prefix, from: ["Red Dark", "red "]) == .option(1))
    check("one prefix match is enough", S.pick("Gr", .prefix, from: ["Red", "Green"]) == .option(1))
    check("two prefix matches are ambiguous", S.pick("Re", .prefix, from: ["Red", "Reed"]) == .ambiguous(2))
    check("two equal titles are ambiguous", S.pick("A", .exact, from: ["A", "a"]) == .ambiguous(2))
    check("exact mode takes no prefix", S.pick("Gr", .exact, from: ["Green"]) == .missing)
    check("an empty title matches nothing", S.pick(" ", .prefix, from: ["Green"]) == .missing)

    let same = FakeDropdown(["Red", "Green"], value: "Red")
    check("the shown value is left alone", S.select("red", match: .exact, on: same).status == "already_selected")
    check("nothing was done to it", same.log.isEmpty)

    let plain = FakeDropdown(["Red", "Green"], value: "Red")
    check(
      "opens, chooses and verifies",
      S.select("Green", match: .exact, on: plain) == .init(status: "selected", acted: true))
    check("in that order", plain.log == ["show", "option 1"])

    let closed = FakeDropdown(["Red", "Green"], value: "Red")
    closed.listsWhenClosed = true
    check("a closed list is chosen from directly", S.select("Gr", match: .prefix, on: closed).status == "selected")
    check("without opening the menu", closed.log == ["option 1"])

    let collision = FakeDropdown(["Red", "Reed", "Green"], value: "Green")
    collision.listsWhenClosed = true
    check(
      "a known collision is refused untouched",
      S.select("Re", match: .prefix, on: collision)
        == .init(status: "prefix_collision_ambiguous", matchCount: 2) && collision.log.isEmpty)
    collision.listsWhenClosed = false
    check(
      "a collision seen in the open menu closes it",
      S.select("Re", match: .prefix, on: collision).status == "prefix_collision_ambiguous"
        && collision.log == ["show", "cancel"])

    let slow = FakeDropdown(["Red", "Green"], value: "Red")
    slow.opensOn = "press"
    check(
      "one recovery opens the menu",
      S.select("Green", match: .exact, on: slow)
        == .init(status: "selected", acted: true, recoveryAttempted: true))
    let stuck = FakeDropdown(["Red", "Green"], value: "Red")
    stuck.opensOn = "never"
    check(
      "a menu that stays closed is refused",
      S.select("Green", match: .exact, on: stuck)
        == .init(status: "menu_did_not_open", recoveryAttempted: true))
    check("after one recovery, and a late menu is closed", stuck.log == ["show", "press", "cancel"])

    let missing = FakeDropdown(["Red"], value: "Red")
    check("a missing option closes the menu", S.select("Blue", match: .exact, on: missing).status == "option_not_found")
    check("and chooses nothing", missing.log == ["show", "cancel"])

    let picks = FakeDropdown(["Red", "Green"], value: "Red")
    picks.itemPress = .unsupported
    check("an option without press is picked", S.select("Green", match: .exact, on: picks).status == "selected")
    let ignored = FakeDropdown(["Red", "Green"], value: "Red")
    ignored.takesChoice = false
    ignored.closesAfterChoice = false
    check(
      "an ignored choice is reported",
      S.select("Green", match: .exact, on: ignored) == .init(status: "selection_unchanged", acted: true))
    check("and its menu is closed", ignored.log.last == "cancel" && !ignored.open)
    let button = FakeDropdown(["Copy"], value: nil)
    check("a control without a value is unverifiable", S.select("Copy", match: .exact, on: button).status == "unverifiable")
    let blocked = FakeDropdown(["Red", "Green"], value: "Red")
    blocked.actionable = false
    check(
      "a blocked control is left alone",
      S.select("Green", match: .exact, on: blocked).status == "control_not_actionable" && blocked.log.isEmpty)
    let slowApp = FakeDropdown(["Red", "Green"], value: "Red")
    slowApp.late = true
    check(
      "nothing is chosen once the time is up",
      S.select("Green", match: .exact, on: slowApp) == .init(status: "timed_out")
        && slowApp.log == ["show", "cancel"])
    let unread = FakeDropdown(["Red", "Green"], value: "Red")
    unread.unreadable = true
    check(
      "titles that cannot be read are never guessed from",
      S.select("Gr", match: .prefix, on: unread).status == "control_not_actionable" && !unread.open)

    let refilled = FakeDropdown(["Red", "Green"], value: "Red")
    refilled.itemPress = .moved
    check(
      "an option that moved is reported as not chosen",
      S.select("Green", match: .exact, on: refilled) == .init(status: "option_not_found")
        && !refilled.open && refilled.value == "Red")

    let row = AXDropdownIdentity(identifier: "row-3", label: "Sound", value: "On")
    check("the same control matches", row.matches(identifier: "row-3", labels: ["sound"], value: "On"))
    check("another row does not", !row.matches(identifier: "row-4", labels: ["Sound"], value: "On"))
    check("another label does not", !row.matches(identifier: "row-3", labels: ["Alerts"], value: "On"))
    check("another value does not", !row.matches(identifier: "row-3", labels: ["Sound"], value: "Off"))
    check("a control without its own label may match", row.matches(identifier: "row-3", labels: [], value: "On"))
    exit(failed ? 1 : 0)
  }
}
