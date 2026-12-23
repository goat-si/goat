// Runs a menu bar command by pressing its item while the menus stay closed.
//
// The item is pressed through Accessibility, so no menu opens, the app does not come forward and nothing
// else gets a key or a click. Whatever is not proven here is handed back untouched: the driver has its own
// menu route for it.

import AppKit
import ApplicationServices
import Foundation

struct AXClosedMenuResult: Equatable {
  enum Status: String {
    /// The item took the press.
    case pressed
    /// The press was sent, but the app did not say whether it took it.
    case unverifiable
    /// The item, or a menu on the way to it, is disabled. Nothing was pressed.
    case disabled
    /// Nothing was pressed; reason says why.
    case handoff
  }

  let status: Status
  var reason: String?
  /// Whether the app was in front. Behind another app, macOS can show an item as disabled until its menu
  /// is validated.
  var appActive = false

  static func handoff(_ reason: String) -> Self { Self(status: .handoff, reason: reason) }

  func toDictionary() -> [String: Any] {
    var out: [String: Any] = [
      "status": status.rawValue, "acted": status == .pressed || status == .unverifiable,
      "appActive": appActive,
    ]
    if let reason { out["reason"] = reason }
    return out
  }
}

enum AXClosedSubmenu<Item> {
  case none
  case items([Item])
  case unreadable
}

enum AXClosedMenuPress { case done, notSent, unknown }

/// What the presser needs from the app. Tests answer it without one.
protocol AXClosedMenuPort: AnyObject {
  associatedtype Item
  /// The menus of the menu bar, or nil when they could not be read whole.
  func menuBarItems() -> [Item]?
  func submenu(of item: Item) -> AXClosedSubmenu<Item>
  /// The item's title, "" for a separator, or nil when it could not be read.
  func title(of item: Item) -> String?
  func isEnabled(_ item: Item) -> Bool?
  func press(_ item: Item) -> AXClosedMenuPress
  /// Whether the command would act on the window the caller named. The menu bar belongs to the whole app.
  func windowIsCurrent() -> Bool
  func appIsActive() -> Bool
  /// False while secure input is on or the screen is locked.
  func mayAct() -> Bool
  func timeIsUp() -> Bool
  func pause(_ milliseconds: Int)
}

enum AXClosedMenu {
  static let maxSegments = 16
  static let validationMs = 120

  /// Whether an app's title is the one asked for. The host already trimmed the wanted text and checked it
  /// against its paste and send rules, so it is taken as it came: only the title is trimmed here. Three
  /// periods also match the ellipsis character, which menu titles use.
  static func matches(_ title: String, _ wanted: String) -> Bool {
    let shown = title.trimmingCharacters(in: .whitespacesAndNewlines)
    return !shown.isEmpty && canonical(shown).elementsEqual(canonical(wanted))
  }

  private static func canonical(_ text: String) -> String.UnicodeScalarView {
    text.replacingOccurrences(of: "...", with: "\u{2026}").precomposedStringWithCanonicalMapping
      .unicodeScalars
  }

  static func press<Port: AXClosedMenuPort>(_ path: [String], on port: Port) -> AXClosedMenuResult {
    // A press on a menu bar title would open its menu, and the Apple menu belongs to the system.
    guard (2...maxSegments).contains(path.count),
      !["Apple", "\u{F8FF}"].contains(where: { matches($0, path[0]) })
    else { return .handoff("path_not_supported") }
    let first = attempt(path, on: port)
    guard first.status == .disabled, first.appActive else { return first }
    // An app that just came forward may not have validated its menus yet.
    port.pause(validationMs)
    return attempt(path, on: port)
  }

  private static func attempt<Port: AXClosedMenuPort>(
    _ path: [String], on port: Port
  ) -> AXClosedMenuResult {
    guard port.mayAct() else { return .handoff("input_blocked") }
    guard port.windowIsCurrent() else { return .handoff("window_not_current") }
    guard var level = port.menuBarItems() else { return .handoff("unreadable") }
    for (depth, segment) in path.enumerated() {
      var found: [Port.Item] = []
      for item in level {
        if port.timeIsUp() { return .handoff("timed_out") }
        guard let title = port.title(of: item) else { return .handoff("unreadable") }
        if matches(title, segment) { found.append(item) }
      }
      guard found.count == 1 else { return .handoff(found.isEmpty ? "not_found" : "ambiguous") }
      guard let enabled = port.isEnabled(found[0]) else { return .handoff("unreadable") }
      guard enabled else { return disabled(port) }
      switch (port.submenu(of: found[0]), depth == path.count - 1) {
      case (.items(let items), false): level = items
      case (.none, true): return pressItem(found[0], titled: segment, on: port)
      case (.unreadable, _): return .handoff("unreadable")
      // The path stops at a submenu, or goes on below an item that has none.
      case (.items, true), (.none, false): return .handoff("not_found")
      }
    }
    return .handoff("not_found")
  }

  /// Checks again right before the press: the app kept running while its menus were read.
  private static func pressItem<Port: AXClosedMenuPort>(
    _ item: Port.Item, titled segment: String, on port: Port
  ) -> AXClosedMenuResult {
    guard let title = port.title(of: item), matches(title, segment) else { return .handoff("changed") }
    guard let enabled = port.isEnabled(item) else { return .handoff("unreadable") }
    guard enabled else { return disabled(port) }
    guard port.mayAct() else { return .handoff("input_blocked") }
    guard port.windowIsCurrent() else { return .handoff("window_not_current") }
    guard !port.timeIsUp() else { return .handoff("timed_out") }
    let active = port.appIsActive()
    switch port.press(item) {
    case .done: return AXClosedMenuResult(status: .pressed, appActive: active)
    case .unknown: return AXClosedMenuResult(status: .unverifiable, appActive: active)
    case .notSent: return .handoff("action_unsupported")
    }
  }

  private static func disabled<Port: AXClosedMenuPort>(_ port: Port) -> AXClosedMenuResult {
    AXClosedMenuResult(status: .disabled, appActive: port.appIsActive())
  }
}

// MARK: - Live menu bar

final class AXLiveClosedMenu: AXClosedMenuPort {
  static let maxItems = 512

  private let pid: Int32
  private let windowID: UInt32
  private let app: AXUIElement
  private let release: () -> Void
  private let end: DispatchTime

  init(pid: Int32, windowID: UInt32, budgetMs: Int) {
    self.pid = pid
    self.windowID = windowID
    (app, release) = AXPidRefcountPool.shared.acquireApplication(pid: pid)
    end = DispatchTime.now() + .milliseconds(budgetMs)
  }

  deinit { release() }

  func menuBarItems() -> [AXUIElement]? {
    element(app, kAXMenuBarAttribute).flatMap(children)
  }

  func submenu(of item: AXUIElement) -> AXClosedSubmenu<AXUIElement> {
    guard let parts = children(item) else { return .unreadable }
    guard let menu = parts.first else { return .none }
    guard string(menu, kAXRoleAttribute) == kAXMenuRole, let items = children(menu) else {
      return .unreadable
    }
    return .items(items)
  }

  func title(of item: AXUIElement) -> String? {
    var value: CFTypeRef?
    switch copy(item, kAXTitleAttribute, &value) {
    case .success: return value as? String ?? ""
    case .noValue, .attributeUnsupported: return ""
    default: return nil
    }
  }

  func isEnabled(_ item: AXUIElement) -> Bool? {
    var value: CFTypeRef?
    guard copy(item, kAXEnabledAttribute, &value) == .success else { return nil }
    return (value as? NSNumber)?.boolValue
  }

  func press(_ item: AXUIElement) -> AXClosedMenuPress {
    switch AXIPC.perform(item, kAXPressAction) {
    case .success: return .done
    case .actionUnsupported, .apiDisabled: return .notSent
    // The app may have run the command before it stopped answering, as when a command opens a modal panel.
    default: return .unknown
    }
  }

  /// The window must be both the focused and the main one. An open sheet or dialog takes the focus, and then
  /// a menu command would act on that instead.
  func windowIsCurrent() -> Bool {
    let raw = CGWindowListCopyWindowInfo(.optionAll, kCGNullWindowID) as? [[String: Any]]
    let records = WindowAXWindowMatch.parseRecords(raw)
    return [kAXFocusedWindowAttribute, kAXMainWindowAttribute].allSatisfy { name in
      guard let window = element(app, name), string(window, kAXRoleAttribute) == kAXWindowRole,
        !timeIsUp(), let frame = AXLiveDropdown.frame(window)
      else { return false }
      let snapshot = PublicAXWindowSnapshot(
        pid: pid, frame: frame, title: string(window, kAXTitleAttribute))
      return WindowAXWindowMatch.matchWindowID(axWindow: snapshot, cgWindows: records) == windowID
    }
  }

  func appIsActive() -> Bool { NSRunningApplication(processIdentifier: pid)?.isActive == true }
  func mayAct() -> Bool { !AXStructuredTextReader.isOSSecureInputActive() }
  func timeIsUp() -> Bool { DispatchTime.now() >= end }
  func pause(_ milliseconds: Int) { usleep(useconds_t(milliseconds * 1_000)) }

  /// Every read goes through here, so a slow app costs at most one more request once the time is up.
  private func copy(_ element: AXUIElement, _ name: String, _ value: inout CFTypeRef?) -> AXError {
    timeIsUp() ? .cannotComplete : AXIPC.copy(element, name, &value)
  }

  private func string(_ element: AXUIElement, _ name: String) -> String? {
    var value: CFTypeRef?
    return copy(element, name, &value) == .success ? value as? String : nil
  }

  private func element(_ parent: AXUIElement, _ name: String) -> AXUIElement? {
    var value: CFTypeRef?
    guard copy(parent, name, &value) == .success, let value,
      CFGetTypeID(value) == AXUIElementGetTypeID()
    else { return nil }
    return unsafeBitCast(value, to: AXUIElement.self)
  }

  /// Every child, or nil when some could not be read or there are too many to be sure of a single match.
  private func children(_ element: AXUIElement) -> [AXUIElement]? {
    guard !timeIsUp() else { return nil }
    var count: CFIndex = 0
    switch AXIPC.count(element, kAXChildrenAttribute, &count) {
    case .success: break
    case .noValue, .attributeUnsupported: return []
    default: return nil
    }
    // Reading a range of an empty list is an error, not an empty list.
    if count == 0 { return [] }
    var values: CFArray?
    guard count < Self.maxItems, !timeIsUp(),
      AXIPC.copyValues(element, kAXChildrenAttribute, max: Self.maxItems, &values) == .success,
      let list = values as? [CFTypeRef], list.count < Self.maxItems,
      list.allSatisfy({ CFGetTypeID($0) == AXUIElementGetTypeID() })
    else { return nil }
    return list.map { unsafeBitCast($0, to: AXUIElement.self) }
  }
}
