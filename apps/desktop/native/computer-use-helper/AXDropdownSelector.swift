// Chooses one option of a pop-up button, menu button or combo box, and checks that it was chosen.
//
// Everything goes through Accessibility actions. No key or click is synthesized, so nothing can land in
// another control when the menu does not open as expected.

import ApplicationServices
import Foundation

enum AXDropdownMatch: String { case exact, prefix }

enum AXDropdownAction { case done, unsupported, failed }

enum AXDropdownPick: Equatable {
  case option(Int)
  case ambiguous(Int)
  case missing
}

struct AXDropdownResult: Equatable {
  /// already_selected, selected, unverifiable, or a refusal code.
  let status: String
  /// Whether an option was activated, so the app may have changed.
  var acted = false
  var recoveryAttempted = false
  var matchCount: Int?

  func toDictionary() -> [String: Any] {
    var out: [String: Any] = [
      "status": status, "acted": acted, "recoveryAttempted": recoveryAttempted,
    ]
    if let matchCount { out["matchCount"] = matchCount }
    return out
  }
}

/// What the selector needs from the control. Tests answer it without an app.
protocol AXDropdownPort: AnyObject {
  /// The value the control shows, or nil when it shows none.
  func shownValue() -> String?
  /// The option titles in menu order, or nil when no menu is exposed.
  func options() -> [String]?
  func menuIsOpen() -> Bool
  /// Whether the control is on screen and no secure input or lock forbids acting.
  func mayAct() -> Bool
  func showMenu() -> AXDropdownAction
  func press() -> AXDropdownAction
  func pressOption(_ index: Int) -> AXDropdownAction
  func pickOption(_ index: Int) -> AXDropdownAction
  func cancelMenu()
  func pause(_ milliseconds: Int)
}

enum AXDropdownSelector {
  static let pollMs = 40
  static let menuWaitMs = 400

  static func normalize(_ title: String) -> String {
    title.trimmingCharacters(in: .whitespacesAndNewlines).precomposedStringWithCompatibilityMapping
      .folding(options: .caseInsensitive, locale: nil)
  }

  /// An exact title wins over longer titles that start the same. Two equally good options are never guessed.
  static func pick(_ target: String, _ match: AXDropdownMatch, from options: [String]) -> AXDropdownPick {
    let wanted = normalize(target)
    guard !wanted.isEmpty else { return .missing }
    let titles = options.map(normalize)
    var found = titles.indices.filter { titles[$0] == wanted }
    if found.isEmpty && match == .prefix {
      found = titles.indices.filter { titles[$0].hasPrefix(wanted) }
    }
    switch found.count {
    case 0: return .missing
    case 1: return .option(found[0])
    default: return .ambiguous(found.count)
    }
  }

  static func select(_ target: String, match: AXDropdownMatch, on port: AXDropdownPort) -> AXDropdownResult {
    if let shown = port.shownValue(), normalize(shown) == normalize(target) {
      return AXDropdownResult(status: "already_selected")
    }
    guard port.mayAct() else { return AXDropdownResult(status: "control_not_actionable") }
    if let listed = port.options(), !listed.isEmpty {
      switch pick(target, match, from: listed) {
      case .ambiguous(let count):
        return AXDropdownResult(status: "prefix_collision_ambiguous", matchCount: count)
      case .option(let index) where !port.menuIsOpen():
        // The closed control lists its options, so the menu need not open.
        let result = activate(index, title: listed[index], on: port, recovered: false)
        if result.status != "selection_unchanged" { return result }
      case .option, .missing: break
      }
    }
    var recovered = false
    if !port.menuIsOpen() {
      _ = port.showMenu()
      if !waitForMenu(port, open: true) {
        guard port.mayAct() else { return AXDropdownResult(status: "control_not_actionable") }
        recovered = true
        _ = port.press()
        guard waitForMenu(port, open: true) else {
          return AXDropdownResult(status: "menu_did_not_open", recoveryAttempted: true)
        }
      }
    }
    let options = port.options() ?? []
    func refuse(_ status: String, _ count: Int? = nil) -> AXDropdownResult {
      port.cancelMenu()
      return AXDropdownResult(status: status, recoveryAttempted: recovered, matchCount: count)
    }
    switch pick(target, match, from: options) {
    case .missing: return refuse("option_not_found")
    case .ambiguous(let count): return refuse("prefix_collision_ambiguous", count)
    case .option(let index):
      guard port.mayAct() else { return refuse("control_not_actionable") }
      return activate(index, title: options[index], on: port, recovered: recovered)
    }
  }

  private static func activate(
    _ index: Int, title: String, on port: AXDropdownPort, recovered: Bool
  ) -> AXDropdownResult {
    let before = port.shownValue()
    if port.pressOption(index) == .unsupported { _ = port.pickOption(index) }
    if !waitForMenu(port, open: false) { port.cancelMenu() }
    let after = port.shownValue()
    let status: String
    if let after, normalize(after) == normalize(title) {
      status = "selected"
    } else if let after, after == before {
      status = "selection_unchanged"
    } else {
      // A menu button shows no choice, and some controls show another text than the option.
      status = "unverifiable"
    }
    return AXDropdownResult(status: status, acted: true, recoveryAttempted: recovered)
  }

  private static func waitForMenu(_ port: AXDropdownPort, open: Bool) -> Bool {
    var waited = 0
    while port.menuIsOpen() != open {
      if waited >= menuWaitMs { return false }
      port.pause(pollMs)
      waited += pollMs
    }
    return true
  }
}

// MARK: - Live control

/// The control the host named: the one drop-down of this app whose frame it saw, in the window it bound.
final class AXLiveDropdown: AXDropdownPort {
  static let roles: Set<String> = ["AXPopUpButton", "AXMenuButton", "AXComboBox"]
  static let maxOptions = 512
  private static let frameTolerance: CGFloat = 2

  private let element: AXUIElement
  private let role: String

  private init(element: AXUIElement, role: String) {
    self.element = element
    self.role = role
  }

  static func find(pid: Int32, windowID: UInt32, role: String, frame: CGRect) -> AXLiveDropdown? {
    guard AXIsProcessTrusted(), roles.contains(role) else { return nil }
    let (app, releaseLease) = AXPidRefcountPool.shared.acquireApplication(pid: pid)
    defer { releaseLease() }
    var hit: AXUIElement?
    guard AXIPC.element(app, at: CGPoint(x: frame.midX, y: frame.midY), &hit) == .success else {
      return nil
    }
    // The hit may be a part of the control, such as its arrow.
    for _ in 0..<4 {
      guard let candidate = hit else { return nil }
      if string(candidate, kAXRoleAttribute) == role, let own = self.frame(candidate),
        near(own, frame), boolean(candidate, kAXEnabledAttribute) == true,
        let window = child(candidate, kAXWindowAttribute), belongs(window, pid: pid, windowID: windowID)
      {
        return AXLiveDropdown(element: candidate, role: role)
      }
      hit = child(candidate, kAXParentAttribute)
    }
    return nil
  }

  func shownValue() -> String? {
    if role == "AXMenuButton" { return nil }
    return Self.string(element, kAXValueAttribute) ?? Self.string(element, kAXTitleAttribute)
  }

  func options() -> [String]? { items()?.map { Self.string($0, kAXTitleAttribute) ?? "" } }

  func menuIsOpen() -> Bool {
    guard let menu = menu(), let frame = Self.frame(menu) else { return false }
    return frame.width > 0 && frame.height > 0
  }

  func mayAct() -> Bool {
    guard !AXStructuredTextReader.isOSSecureInputActive(), let frame = Self.frame(element) else {
      return false
    }
    return frame.width > 0 && frame.height > 0
  }

  func showMenu() -> AXDropdownAction { Self.action(AXIPC.perform(element, kAXShowMenuAction)) }
  func press() -> AXDropdownAction { Self.action(AXIPC.perform(element, kAXPressAction)) }
  func pressOption(_ index: Int) -> AXDropdownAction { perform(index, kAXPressAction) }
  func pickOption(_ index: Int) -> AXDropdownAction { perform(index, kAXPickAction) }
  func cancelMenu() { if let menu = menu() { _ = AXIPC.perform(menu, kAXCancelAction) } }
  func pause(_ milliseconds: Int) { usleep(useconds_t(milliseconds * 1_000)) }

  private func perform(_ index: Int, _ action: String) -> AXDropdownAction {
    guard let items = items(), items.indices.contains(index) else { return .failed }
    return Self.action(AXIPC.perform(items[index], action))
  }

  private func menu() -> AXUIElement? {
    Self.children(element, max: 16)?.first {
      ["AXMenu", "AXList"].contains(Self.string($0, kAXRoleAttribute) ?? "")
    }
  }

  private func items() -> [AXUIElement]? { menu().flatMap { Self.children($0, max: Self.maxOptions) } }

  private static func action(_ error: AXError) -> AXDropdownAction {
    switch error {
    case .success: return .done
    case .actionUnsupported: return .unsupported
    default: return .failed
    }
  }

  private static func near(_ a: CGRect, _ b: CGRect) -> Bool {
    [a.minX - b.minX, a.minY - b.minY, a.width - b.width, a.height - b.height]
      .allSatisfy { abs($0) <= frameTolerance }
  }

  private static func belongs(_ window: AXUIElement, pid: Int32, windowID: UInt32) -> Bool {
    guard let frame = frame(window) else { return false }
    let raw = CGWindowListCopyWindowInfo(.optionAll, kCGNullWindowID) as? [[String: Any]]
    let snapshot = PublicAXWindowSnapshot(
      pid: pid, frame: frame, title: string(window, kAXTitleAttribute))
    return WindowAXWindowMatch.matchWindowID(
      axWindow: snapshot, cgWindows: WindowAXWindowMatch.parseRecords(raw)) == windowID
  }

  private static func string(_ element: AXUIElement, _ name: String) -> String? {
    var value: CFTypeRef?
    return AXIPC.copy(element, name, &value) == .success ? value as? String : nil
  }

  private static func boolean(_ element: AXUIElement, _ name: String) -> Bool? {
    var value: CFTypeRef?
    return AXIPC.copy(element, name, &value) == .success ? (value as? NSNumber)?.boolValue : nil
  }

  private static func child(_ element: AXUIElement, _ name: String) -> AXUIElement? {
    var value: CFTypeRef?
    guard AXIPC.copy(element, name, &value) == .success, let value,
      CFGetTypeID(value) == AXUIElementGetTypeID()
    else { return nil }
    return unsafeBitCast(value, to: AXUIElement.self)
  }

  private static func children(_ element: AXUIElement, max: Int) -> [AXUIElement]? {
    var values: CFArray?
    guard AXIPC.copyValues(element, kAXChildrenAttribute, max: max, &values) == .success,
      let list = values as? [CFTypeRef],
      list.allSatisfy({ CFGetTypeID($0) == AXUIElementGetTypeID() })
    else { return nil }
    return list.map { unsafeBitCast($0, to: AXUIElement.self) }
  }

  private static func frame(_ element: AXUIElement) -> CGRect? {
    var position: CFTypeRef?
    var size: CFTypeRef?
    guard AXIPC.copy(element, kAXPositionAttribute, &position) == .success,
      AXIPC.copy(element, kAXSizeAttribute, &size) == .success, let position, let size,
      CFGetTypeID(position) == AXValueGetTypeID(), CFGetTypeID(size) == AXValueGetTypeID()
    else { return nil }
    var origin = CGPoint.zero
    var extent = CGSize.zero
    guard AXValueGetValue(unsafeBitCast(position, to: AXValue.self), .cgPoint, &origin),
      AXValueGetValue(unsafeBitCast(size, to: AXValue.self), .cgSize, &extent)
    else { return nil }
    return CGRect(origin: origin, size: extent)
  }
}
