// Strictly public macOS Accessibility (ApplicationServices) reliability helpers:
// 1. Structured text read (AXStringForRange / AXAttributedStringForRange / AXRangeForLine / AXValue)
//    with fail-closed AXRole + AXSubrole + ancestor + OS secure-input checks.
// 2. Silent AXValue readback detection (pure comparator for set_value verification).
// 3. Deterministic element recovery matching (pure multi-signal matcher).
// 4. Menubar AX shortcut traversal & AXMenuItemCmdModifiers decoding (inverted NoCommand bit 3).

import ApplicationServices
import CoreGraphics
import Foundation

// MARK: - Structured Text Read

struct AXTextRange: Equatable {
  let location: Int
  let length: Int

  func toDictionary() -> [String: Int] {
    ["location": location, "length": length]
  }
}

struct AXStructuredTextResult: Equatable {
  let text: String
  let characterCount: Int
  let selectedText: String?
  let selectedRange: AXTextRange?
  let visibleRange: AXTextRange?
  let insertionPointLine: Int?
  let source: String
  let truncated: Bool

  func toDictionary() -> [String: Any] {
    var out: [String: Any] = [
      "text": text,
      "characterCount": characterCount,
      "source": source,
      "truncated": truncated,
    ]
    if let selectedText { out["selectedText"] = selectedText }
    if let selectedRange { out["selectedRange"] = selectedRange.toDictionary() }
    if let visibleRange { out["visibleRange"] = visibleRange.toDictionary() }
    if let insertionPointLine { out["insertionPointLine"] = insertionPointLine }
    return out
  }
}

enum AXStructuredTextError: String, Error, Equatable {
  case accessibilityNotGranted = "accessibility_not_granted"
  case secureFieldRefused = "secure_field_refused"
  case secureInputActive = "secure_input_active"
  case elementUnavailable = "element_unavailable"
  case roleUnknown = "role_unknown"
  case unreadable = "unreadable"
}

enum AXStructuredTextReader {
  static let maxCharacters = 65_536
  static let maxAncestorDepth = 32

  /// Fail-closed check for secure roles/subroles. Standard NSSecureTextField reports
  /// AXRole = "AXTextField" with AXSubrole = "AXSecureTextField"; unreadable subrole on an
  /// AXTextField fails closed just like WindowAXObserver.swift.
  static func isSecureOrUnknown(role: String?, subrole: String?, subroleReadable: Bool) -> Bool {
    guard let role, !role.isEmpty, role != "AXUnknown" else { return true }
    if role == "AXSecureTextField" { return true }
    if subrole == "AXSecureTextField" { return true }
    if role == "AXTextField" && !subroleReadable { return true }
    return false
  }

  /// Clamps a requested character range so parameterized AX queries stay bounded.
  static func clampedRange(location: Int, length: Int, totalCharacters: Int?) -> (CFRange, Bool) {
    let safeLoc = max(0, location)
    let available = totalCharacters.map { max(0, $0 - safeLoc) } ?? maxCharacters
    let requested = length > 0 ? length : available
    let capped = min(requested, min(available, maxCharacters))
    let truncated = requested > capped || (totalCharacters.map { safeLoc + capped < $0 } ?? false)
    return (CFRange(location: safeLoc, length: max(0, capped)), truncated)
  }

  /// Reads structured text from a live focused element of `pid` (strictly public AX APIs).
  /// Fails closed if Accessibility is untrusted, OS secure input is active, or the element or any
  /// ancestor (depth <= 32) is secure or unknown.
  static func readFocused(pid: Int32) -> Result<AXStructuredTextResult, AXStructuredTextError> {
    guard AXIsProcessTrusted() else { return .failure(.accessibilityNotGranted) }
    guard !isOSSecureInputActive() else { return .failure(.secureInputActive) }
    guard pid > 0 else { return .failure(.elementUnavailable) }

    let (app, releaseLease) = AXPidRefcountPool.shared.acquireApplication(pid: pid)
    defer { releaseLease() }
    var focusedRef: CFTypeRef?
    let focusErr = AXUIElementCopyAttributeValue(
      app, kAXFocusedUIElementAttribute as CFString, &focusedRef)
    guard focusErr == .success, let focusedRef,
      CFGetTypeID(focusedRef) == AXUIElementGetTypeID()
    else {
      return .failure(.elementUnavailable)
    }
    let element = unsafeBitCast(focusedRef, to: AXUIElement.self)
    return readElement(element, app: app)
  }

  static func readElement(
    _ element: AXUIElement,
    app: AXUIElement
  ) -> Result<AXStructuredTextResult, AXStructuredTextError> {
    guard !isOSSecureInputActive() else { return .failure(.secureInputActive) }
    if let failure = secureRefusalForChain(element, app: app) {
      return .failure(failure)
    }

    let totalChars = copyInt(element, kAXNumberOfCharactersAttribute)
    let selectedRange = copyCFRange(element, kAXSelectedTextRangeAttribute)
    let visibleRange = copyCFRange(element, kAXVisibleCharacterRangeAttribute)
    let insertionLine = copyInt(element, kAXInsertionPointLineNumberAttribute)

    var text: String?
    var source = "ax_value"
    var truncated = false

    if let totalChars, totalChars >= 0 {
      let (range, wasTruncated) = clampedRange(location: 0, length: totalChars, totalCharacters: totalChars)
      truncated = wasTruncated
      if let rangeText = copyStringForRange(element, range: range) {
        text = rangeText
        source = "ax_string_for_range"
      } else if let attrText = copyAttributedPlainStringForRange(element, range: range) {
        text = attrText
        source = "ax_attributed_string"
      }
    }

    if text == nil {
      if let rawValue = copyString(element, kAXValueAttribute) {
        if rawValue.count > maxCharacters {
          text = String(rawValue.prefix(maxCharacters))
          truncated = true
        } else {
          text = rawValue
        }
        source = "ax_value"
      } else if let title = copyString(element, kAXTitleAttribute) {
        if title.count > maxCharacters {
          text = String(title.prefix(maxCharacters))
          truncated = true
        } else {
          text = title
        }
        source = "ax_title"
      }
    }

    // Read selected text BEFORE post-read re-verification so a mid-read transition drops it too.
    let selectedText: String? = copyString(element, kAXSelectedTextAttribute).map { raw in
      raw.count > maxCharacters ? String(raw.prefix(maxCharacters)) : raw
    }

    // Re-verify OS secure input, screen lock, and element chain after ALL reads.
    guard !isOSSecureInputActive() else { return .failure(.secureInputActive) }
    if let failure = secureRefusalForChain(element, app: app) {
      return .failure(failure)
    }

    guard let finalText = text else { return .failure(.unreadable) }

    return .success(
      AXStructuredTextResult(
        text: finalText,
        characterCount: totalChars ?? finalText.count,
        selectedText: selectedText,
        selectedRange: selectedRange.map { AXTextRange(location: $0.location, length: $0.length) },
        visibleRange: visibleRange.map { AXTextRange(location: $0.location, length: $0.length) },
        insertionPointLine: insertionLine,
        source: source,
        truncated: truncated))
  }

  private static func isOSSecureInputActive() -> Bool {
    // Fail closed when session dictionary cannot be read or console screen is locked.
    guard let session = CGSessionCopyCurrentDictionary() as? [String: Any] else { return true }
    if (session["CGSSessionScreenIsLocked"] as? Bool) == true
      || ((session["CGSSessionScreenIsLocked"] as? NSNumber)?.boolValue == true)
    {
      return true
    }
    if let pid = (session["kCGSSessionSecureInputPID"] as? NSNumber)?.intValue, pid > 0 {
      return true
    }
    return false
  }

  private static func secureRefusalForChain(
    _ element: AXUIElement,
    app: AXUIElement
  ) -> AXStructuredTextError? {
    var node: AXUIElement = element
    var visited: [AXUIElement] = []
    for _ in 0..<maxAncestorDepth {
      if CFEqual(node, app) { return nil }
      if visited.contains(where: { CFEqual($0, node) }) { return .secureFieldRefused }
      visited.append(node)

      var roleRef: CFTypeRef?
      let roleErr = AXUIElementCopyAttributeValue(node, kAXRoleAttribute as CFString, &roleRef)
      guard roleErr == .success, let role = roleRef as? String else { return .roleUnknown }

      var subroleRef: CFTypeRef?
      let subroleErr = AXUIElementCopyAttributeValue(
        node, kAXSubroleAttribute as CFString, &subroleRef)
      let subroleReadable = (subroleErr == .success || subroleErr == .noValue || subroleErr == .attributeUnsupported)
      let subrole = (subroleErr == .success) ? (subroleRef as? String) : nil

      if isSecureOrUnknown(role: role, subrole: subrole, subroleReadable: subroleReadable) {
        return .secureFieldRefused
      }

      var parentRef: CFTypeRef?
      let parentErr = AXUIElementCopyAttributeValue(node, kAXParentAttribute as CFString, &parentRef)
      // Fail closed on detached/missing AXParent before reaching the AXApplication root so an
      // element cannot escape secure-ancestor verification.
      guard parentErr == .success, let parentRef,
        CFGetTypeID(parentRef) == AXUIElementGetTypeID()
      else { return .secureFieldRefused }
      node = unsafeBitCast(parentRef, to: AXUIElement.self)
    }
    return .secureFieldRefused
  }

  private static func copyString(_ element: AXUIElement, _ attr: String) -> String? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, attr as CFString, &value) == .success,
      let str = value as? String
    else { return nil }
    return str
  }

  private static func copyInt(_ element: AXUIElement, _ attr: String) -> Int? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, attr as CFString, &value) == .success,
      let num = value as? NSNumber,
      CFGetTypeID(num) != CFBooleanGetTypeID()
    else { return nil }
    return num.intValue
  }

  private static func copyCFRange(_ element: AXUIElement, _ attr: String) -> CFRange? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, attr as CFString, &value) == .success,
      let value, CFGetTypeID(value) == AXValueGetTypeID()
    else { return nil }
    var range = CFRange(location: 0, length: 0)
    guard AXValueGetValue(unsafeBitCast(value, to: AXValue.self), .cfRange, &range),
      range.location >= 0, range.length >= 0
    else { return nil }
    return range
  }

  private static func copyStringForRange(_ element: AXUIElement, range: CFRange) -> String? {
    var mutableRange = range
    guard let axRange = AXValueCreate(.cfRange, &mutableRange) else { return nil }
    var value: CFTypeRef?
    guard
      AXUIElementCopyParameterizedAttributeValue(
        element, kAXStringForRangeParameterizedAttribute as CFString, axRange, &value) == .success,
      let str = value as? String
    else { return nil }
    return str
  }

  private static func copyAttributedPlainStringForRange(
    _ element: AXUIElement, range: CFRange
  ) -> String? {
    var mutableRange = range
    guard let axRange = AXValueCreate(.cfRange, &mutableRange) else { return nil }
    var value: CFTypeRef?
    guard
      AXUIElementCopyParameterizedAttributeValue(
        element, kAXAttributedStringForRangeParameterizedAttribute as CFString, axRange, &value)
        == .success,
      let attr = value as? NSAttributedString
    else { return nil }
    // Plain text only; never serialize arbitrary NSAttributedString attributes.
    return attr.string
  }
}

// MARK: - Silent AXValue Readback Detection

enum AXValueReadbackVerdict: String, Equatable {
  case matched = "matched"
  case idempotentAlreadyEqual = "idempotent_already_equal"
  case silentDropUnchanged = "silent_drop_unchanged"
  case transformedOrDiverged = "transformed_or_diverged"
  case secureSkipped = "secure_skipped"
  case unreadable = "unreadable"
}

enum AXValueReadback {
  static func normalize(_ value: String, role: String) -> String {
    if role == "AXTextArea" {
      return value.replacingOccurrences(of: "\r\n", with: "\n")
        .replacingOccurrences(of: "\r", with: "\n")
    }
    return value
  }

  static func evaluate(
    before: String?,
    requested: String,
    after: String?,
    role: String,
    isSecure: Bool,
    fullWindowTreeUnchanged: Bool
  ) -> AXValueReadbackVerdict {
    if isSecure || role == "AXSecureTextField" { return .secureSkipped }
    let normReq = normalize(requested, role: role)
    if let before, normalize(before, role: role) == normReq {
      return .idempotentAlreadyEqual
    }
    guard let after else { return .unreadable }
    let normAfter = normalize(after, role: role)
    if normAfter == normReq {
      return .matched
    }
    if let before, normalize(before, role: role) == normAfter, fullWindowTreeUnchanged {
      return .silentDropUnchanged
    }
    return .transformedOrDiverged
  }
}

// MARK: - Menubar AX Shortcuts

struct AXMenubarShortcut: Equatable {
  let path: [String]
  let title: String
  let shortcut: String?
  let modifiers: [String]
  let key: String?
  let enabled: Bool

  func toDictionary() -> [String: Any] {
    var dict: [String: Any] = [
      "path": path,
      "title": title,
      "modifiers": modifiers,
      "enabled": enabled,
    ]
    if let shortcut { dict["shortcut"] = shortcut }
    if let key { dict["key"] = key }
    return dict
  }
}

enum AXMenubarShortcuts {
  static let maxDepth = 6
  static let maxItems = 256

  /// Public macOS AXMenuItemCmdModifiers bitmask:
  /// - Bit 0 (1): Shift
  /// - Bit 1 (2): Option
  /// - Bit 2 (4): Control
  /// - Bit 3 (8): NoCommand (INVERTED: when unset, Command IS present!)
  static func decodeModifiers(_ bits: Int) -> [String] {
    var result: [String] = []
    if (bits & 8) == 0 { result.append("cmd") }
    if (bits & 4) != 0 { result.append("ctrl") }
    if (bits & 2) != 0 { result.append("option") }
    if (bits & 1) != 0 { result.append("shift") }
    return result
  }

  /// Maps common macOS virtual key codes from `AXMenuItemCmdVirtualKey` to canonical key names
  /// matching Rust `guards/keys.rs` (`enter`, `backspace`, `forward_delete`).
  static func virtualKeyName(_ code: Int) -> String? {
    switch code {
    case 36: return "enter"
    case 48: return "tab"
    case 49: return "space"
    case 51: return "backspace"
    case 53: return "Escape"
    case 115: return "home"
    case 116: return "pageup"
    case 117: return "forward_delete"
    case 119: return "end"
    case 121: return "pagedown"
    case 123: return "left"
    case 124: return "right"
    case 125: return "down"
    case 126: return "up"
    case 122: return "f1"
    case 120: return "f2"
    case 99: return "f3"
    case 118: return "f4"
    case 96: return "f5"
    case 97: return "f6"
    case 98: return "f7"
    case 100: return "f8"
    case 101: return "f9"
    case 109: return "f10"
    case 103: return "f11"
    case 111: return "f12"
    default: return nil
    }
  }

  /// Formats canonical chord string (e.g. "Cmd+Shift+S") from AX menu item attributes.
  static func formatChord(cmdChar: String?, modifiersBits: Int?, virtualKey: Int?) -> (
    shortcut: String?, modifiers: [String], key: String?
  ) {
    let trimmedChar = cmdChar?.trimmingCharacters(in: .whitespacesAndNewlines)
    let key: String?
    if let c = trimmedChar, !c.isEmpty {
      key = c.uppercased()
    } else if let vk = virtualKey, let name = virtualKeyName(vk) {
      key = name
    } else {
      return (nil, [], nil)
    }
    let mods = decodeModifiers(modifiersBits ?? 0)
    let labels = mods.map { mod -> String in
      switch mod {
      case "cmd": return "Cmd"
      case "ctrl": return "Ctrl"
      case "option": return "Option"
      case "shift": return "Shift"
      default: return mod
      }
    }
    let chord = (labels + [key!]).joined(separator: "+")
    return (chord, mods, key)
  }

  /// Destructive / OS-level shortcut filter matching host guard baseline.
  static func isBlockedShortcut(modifiers: [String], key: String?) -> Bool {
    guard let key else { return false }
    let k = key.lowercased()
    let hasCmd = modifiers.contains("cmd")
    let hasCtrl = modifiers.contains("ctrl")
    let hasOpt = modifiers.contains("option")
    let hasShift = modifiers.contains("shift")
    if hasCmd && k == "q" && !hasShift && !hasOpt && !hasCtrl { return true }
    if hasCmd && hasOpt && k == "escape" { return true }
    if hasCmd && hasCtrl && k == "q" { return true }
    return false
  }

  /// Lists live menubar shortcuts for `pid` using strictly public `kAXMenuBarAttribute`.
  static func list(pid: Int32) -> Result<[AXMenubarShortcut], AXStructuredTextError> {
    guard AXIsProcessTrusted() else { return .failure(.accessibilityNotGranted) }
    guard pid > 0 else { return .failure(.elementUnavailable) }

    let (app, releaseLease) = AXPidRefcountPool.shared.acquireApplication(pid: pid)
    defer { releaseLease() }
    var menuBarRef: CFTypeRef?
    guard
      AXUIElementCopyAttributeValue(app, kAXMenuBarAttribute as CFString, &menuBarRef) == .success,
      let menuBarRef, CFGetTypeID(menuBarRef) == AXUIElementGetTypeID()
    else {
      return .failure(.elementUnavailable)
    }
    let menuBar = unsafeBitCast(menuBarRef, to: AXUIElement.self)
    var out: [AXMenubarShortcut] = []
    var visited = 0
    walkChildren(menuBar, prefix: [], depth: 0, visited: &visited, into: &out)
    return .success(out)
  }

  private static let maxVisitedNodes = 2048

  private static func walkChildren(
    _ container: AXUIElement,
    prefix: [String],
    depth: Int,
    visited: inout Int,
    into out: inout [AXMenubarShortcut]
  ) {
    guard depth < maxDepth, out.count < maxItems, visited < maxVisitedNodes else { return }
    var childrenRef: CFTypeRef?
    guard
      AXUIElementCopyAttributeValue(container, kAXChildrenAttribute as CFString, &childrenRef)
        == .success,
      let list = childrenRef as? [CFTypeRef]
    else { return }

    for raw in list {
      guard out.count < maxItems, visited < maxVisitedNodes,
        CFGetTypeID(raw) == AXUIElementGetTypeID()
      else { continue }
      visited += 1
      let el = unsafeBitCast(raw, to: AXUIElement.self)
      var roleRef: CFTypeRef?
      _ = AXUIElementCopyAttributeValue(el, kAXRoleAttribute as CFString, &roleRef)
      let role = (roleRef as? String) ?? ""
      var titleRef: CFTypeRef?
      _ = AXUIElementCopyAttributeValue(el, kAXTitleAttribute as CFString, &titleRef)
      let title = ((titleRef as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)

      // Skip Apple system menu ( / "Apple") at top level.
      if depth == 0 && (title == "Apple" || title == "\u{F8FF}") { continue }

      if role == "AXMenu" {
        walkChildren(el, prefix: prefix, depth: depth + 1, visited: &visited, into: &out)
        continue
      }

      let nextPath = title.isEmpty ? prefix : prefix + [title]
      if role == "AXMenuItem" && !title.isEmpty {
        var enabledRef: CFTypeRef?
        _ = AXUIElementCopyAttributeValue(el, kAXEnabledAttribute as CFString, &enabledRef)
        let enabled = (enabledRef as? NSNumber)?.boolValue ?? true
        var cmdCharRef: CFTypeRef?
        _ = AXUIElementCopyAttributeValue(el, "AXMenuItemCmdChar" as CFString, &cmdCharRef)
        var cmdModsRef: CFTypeRef?
        _ = AXUIElementCopyAttributeValue(el, "AXMenuItemCmdModifiers" as CFString, &cmdModsRef)
        var cmdVkRef: CFTypeRef?
        _ = AXUIElementCopyAttributeValue(el, "AXMenuItemCmdVirtualKey" as CFString, &cmdVkRef)
        let (shortcut, mods, key) = formatChord(
          cmdChar: cmdCharRef as? String,
          modifiersBits: (cmdModsRef as? NSNumber)?.intValue,
          virtualKey: (cmdVkRef as? NSNumber)?.intValue)
        // Only collect items that actually carry a shortcut so shortcut-less rows cannot crowd out
        // real shortcuts against `maxItems`.
        if shortcut != nil && !isBlockedShortcut(modifiers: mods, key: key) {
          out.append(
            AXMenubarShortcut(
              path: nextPath, title: title, shortcut: shortcut, modifiers: mods, key: key,
              enabled: enabled))
        }
      }
      walkChildren(el, prefix: nextPath, depth: depth + 1, visited: &visited, into: &out)
    }
  }
}

// MARK: - H-08 Surrogate-Safe <= 32 UTF-16 Chunker

enum UTF16Chunker {
  static let maxCodeUnits = 32
  static let minCodeUnits = 2

  /// Splits `text` on Unicode scalar boundaries so every chunk has `<= maxUnits` UTF-16 code units
  /// (clamped to `>= 2`) and supplementary-plane surrogate pairs (emoji, CJK Ext-B+) are never split.
  static func split(_ text: String, maxUnits: Int = maxCodeUnits) -> [String] {
    guard !text.isEmpty else { return [] }
    let cap = max(minCodeUnits, maxUnits)
    var chunks: [String] = []
    var current = String.UnicodeScalarView()
    var currentUnits = 0

    for scalar in text.unicodeScalars {
      let scalarUnits = UTF16.width(scalar)
      if currentUnits > 0 && currentUnits + scalarUnits > cap {
        chunks.append(String(current))
        current = String.UnicodeScalarView()
        currentUnits = 0
      }
      current.append(scalar)
      currentUnits += scalarUnits
    }
    if !current.isEmpty {
      chunks.append(String(current))
    }
    return chunks
  }
}

// MARK: - H-08 PID Refcount Delayed AX Release Pool (Public ApplicationServices Only)

final class AXPidRefcountPool {
  struct Stats: Equatable {
    let activePids: Int
    let pendingReleasePids: Int
    let totalAcquires: Int
    let reuseHits: Int
    let delayedReleases: Int
    let forceReleases: Int
  }

  private struct Entry {
    var element: AnyObject
    var refCount: Int
    var releaseAfterMs: Int64?
  }

  static let defaultGraceMs: Int64 = 2_000
  static let maxPooledPids = 64
  static let shared = AXPidRefcountPool()

  private let lock = NSLock()
  private let graceMs: Int64
  private let nowMs: () -> Int64
  private let createElement: (Int32) -> AnyObject
  private var entries: [Int32: Entry] = [:]
  private var totalAcquires = 0
  private var reuseHits = 0
  private var delayedReleases = 0
  private var forceReleases = 0

  init(
    graceMs: Int64 = defaultGraceMs,
    nowMs: @escaping () -> Int64 = { Int64(DispatchTime.now().uptimeNanoseconds / 1_000_000) },
    createElement: @escaping (Int32) -> AnyObject = { pid in
      AXUIElementCreateApplication(pid) as AnyObject
    }
  ) {
    self.graceMs = max(0, graceMs)
    self.nowMs = nowMs
    self.createElement = createElement
  }

  func acquire(pid: Int32) -> (element: AnyObject, release: () -> Void) {
    let now = nowMs()
    lock.lock()
    totalAcquires += 1
    let element: AnyObject
    if var existing = entries[pid] {
      existing.refCount += 1
      existing.releaseAfterMs = nil
      entries[pid] = existing
      reuseHits += 1
      element = existing.element
    } else {
      reapExpiredLocked(now: now)
      if entries.count >= Self.maxPooledPids,
        let oldest = entries.filter({ $0.value.refCount == 0 }).min(by: {
          ($0.value.releaseAfterMs ?? Int64.max) < ($1.value.releaseAfterMs ?? Int64.max)
        })?.key
      {
        entries.removeValue(forKey: oldest)
        delayedReleases += 1
      }
      let created = createElement(pid)
      entries[pid] = Entry(element: created, refCount: 1, releaseAfterMs: nil)
      element = created
    }
    lock.unlock()

    var released = false
    let releaseLock = NSLock()
    let release: () -> Void = { [weak self] in
      releaseLock.lock()
      guard !released else { releaseLock.unlock(); return }
      released = true
      releaseLock.unlock()
      self?.releasePid(pid)
    }
    return (element, release)
  }

  func acquireApplication(pid: Int32) -> (AXUIElement, () -> Void) {
    let (obj, release) = acquire(pid: pid)
    return (unsafeBitCast(obj, to: AXUIElement.self), release)
  }

  func releasePid(_ pid: Int32) {
    let now = nowMs()
    lock.lock()
    if var existing = entries[pid] {
      existing.refCount = max(0, existing.refCount - 1)
      if existing.refCount == 0 {
        existing.releaseAfterMs = now + graceMs
      }
      entries[pid] = existing
    }
    reapExpiredLocked(now: now)
    lock.unlock()
  }

  @discardableResult
  func reapExpired() -> [Int32] {
    let now = nowMs()
    lock.lock()
    let removed = reapExpiredLocked(now: now)
    lock.unlock()
    return removed
  }

  @discardableResult
  private func reapExpiredLocked(now: Int64) -> [Int32] {
    let expired = entries.compactMap { pid, entry -> Int32? in
      guard entry.refCount == 0, let deadline = entry.releaseAfterMs, now >= deadline else {
        return nil
      }
      return pid
    }
    for pid in expired {
      entries.removeValue(forKey: pid)
      delayedReleases += 1
    }
    return expired
  }

  @discardableResult
  func forceRelease(pid: Int32) -> Bool {
    lock.lock()
    defer { lock.unlock() }
    if entries.removeValue(forKey: pid) != nil {
      forceReleases += 1
      return true
    }
    return false
  }

  @discardableResult
  func forceReleaseAll() -> Int {
    lock.lock()
    defer { lock.unlock() }
    let count = entries.count
    entries.removeAll()
    forceReleases += count
    return count
  }

  func stats() -> Stats {
    lock.lock()
    defer { lock.unlock() }
    let active = entries.values.filter { $0.refCount > 0 }.count
    let pending = entries.values.filter { $0.refCount == 0 }.count
    return Stats(
      activePids: active,
      pendingReleasePids: pending,
      totalAcquires: totalAcquires,
      reuseHits: reuseHits,
      delayedReleases: delayedReleases,
      forceReleases: forceReleases)
  }
}
