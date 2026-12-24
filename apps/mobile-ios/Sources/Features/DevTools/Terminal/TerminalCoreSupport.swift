#if canImport(UIKit) && canImport(GhosttyKit)
import Foundation
import GhosttyKit
import QuartzCore
import UIKit

// Ghostty invokes these callbacks on its own I/O threads. Keep the C closures
// outside the UIView's main-actor context; input is handed back to the main queue.
func terminalRuntimeConfig(userdata: UnsafeMutableRawPointer) -> ghostty_runtime_config_s {
  ghostty_runtime_config_s(
    userdata: userdata,
    supports_selection_clipboard: false,
    wakeup_cb: { _ in },
    action_cb: { _, target, action in recordHoveredTerminalLink(target: target, action: action) },
    read_clipboard_cb: { _, _, _, _, _, _ in GHOSTTY_CLIPBOARD_READ_UNSUPPORTED },
    confirm_read_clipboard_cb: { _, _, _, _ in },
    // A program's copy (OSC 52) is taken from its output instead, with the web limits (TerminalOSC52.swift).
    write_clipboard_cb: { _, _, _, _, _ in },
    close_surface_cb: { _, _ in }
  )
}

/// Ghostty names the link under the pointer, plain or OSC 8, while ghostty_surface_mouse_pos runs on the main thread.
/// Every other action stays declined.
private func recordHoveredTerminalLink(target: ghostty_target_s, action: ghostty_action_s) -> Bool {
  guard action.tag == GHOSTTY_ACTION_MOUSE_OVER_LINK, target.tag == GHOSTTY_TARGET_SURFACE, Thread.isMainThread,
        let surface = target.target.surface, let userdata = ghostty_surface_userdata(surface) else { return false }
  let over = action.action.mouse_over_link
  let link = over.url.flatMap { over.len > 0 ? String(data: Data(bytes: $0, count: Int(over.len)), encoding: .utf8) : nil }
  let view = UInt(bitPattern: userdata)
  MainActor.assumeIsolated {
    guard let view = UnsafeMutableRawPointer(bitPattern: view) else { return }
    Unmanaged<GoatTerminalCoreView>.fromOpaque(view).takeUnretainedValue().hoveredLink = link
  }
  return true
}

/// The surface does not retain the sink: keep it until the surface is freed.
func installTerminalWriteCallback(surface: ghostty_surface_t, sink: TerminalReplySink) {
  ghostty_surface_set_write_callback(surface, { userdata, data, len in
    guard let userdata, let data, len > 0 else { return }
    Unmanaged<TerminalReplySink>.fromOpaque(userdata).takeUnretainedValue().receive(Data(bytes: data, count: len))
  }, Unmanaged.passUnretained(sink).toOpaque())
}

@MainActor enum GhosttyRuntime {
  static let lock = NSLock()
  static var initialized = false

  static func ensureInitialized() -> Bool {
    lock.lock()
    defer { lock.unlock() }

    if initialized {
      return true
    }

    let result = ghostty_init(0, nil)
    initialized = result == GHOSTTY_SUCCESS
    return initialized
  }
}

/// While a text field is first responder, iPadOS may consume presses before pressesBegan.
/// Priority UIKeyCommands capture terminal shortcuts before the text-input system handles them.
/// The bytes each press sends come from TerminalHardwareKeyMap.
@MainActor enum TerminalHardwareKeyEncoder {
  static func makeKeyCommands(action: Selector) -> [UIKeyCommand] {
    var commands: [UIKeyCommand] = []

    let specialInputs = [
      UIKeyCommand.inputEscape,
      UIKeyCommand.inputUpArrow,
      UIKeyCommand.inputDownArrow,
      UIKeyCommand.inputLeftArrow,
      UIKeyCommand.inputRightArrow,
      "\t",
      UIKeyCommand.inputDelete,
      UIKeyCommand.inputHome,
      UIKeyCommand.inputEnd,
      UIKeyCommand.inputPageUp,
      UIKeyCommand.inputPageDown,
    ]
    for input in specialInputs {
      commands.append(makeCommand(input: input, modifierFlags: [], action: action))
    }
    commands.append(makeCommand(input: "\t", modifierFlags: .shift, action: action))

    for chord in TerminalHardwareKeyMap.characterChords {
      let flags = modifierFlags(for: chord.modifiers)
      for character in chord.characters {
        commands.append(makeCommand(input: String(character), modifierFlags: flags, action: action))
      }
    }

    return commands
  }

  static func modifierFlags(for modifiers: TerminalHardwareKeyModifiers) -> UIKeyModifierFlags {
    var flags: UIKeyModifierFlags = []
    if modifiers.contains(.shift) { flags.insert(.shift) }
    if modifiers.contains(.control) { flags.insert(.control) }
    if modifiers.contains(.alternate) { flags.insert(.alternate) }
    return flags
  }

  static func makeCommand(
    input: String,
    modifierFlags: UIKeyModifierFlags,
    action: Selector
  ) -> UIKeyCommand {
    let command = UIKeyCommand(input: input, modifierFlags: modifierFlags, action: action)
    command.wantsPriorityOverSystemBehavior = true
    return command
  }

  static func sequence(input: String, modifiers: UIKeyModifierFlags) -> String? {
    var keyModifiers: TerminalHardwareKeyModifiers = []
    if modifiers.contains(.shift) { keyModifiers.insert(.shift) }
    if modifiers.contains(.control) { keyModifiers.insert(.control) }
    if modifiers.contains(.alternate) { keyModifiers.insert(.alternate) }
    return TerminalHardwareKeyMap.sequence(for: key(for: input), modifiers: keyModifiers)
  }

  static func key(for input: String) -> TerminalHardwareKey {
    switch input {
    case UIKeyCommand.inputEscape:
      return .escape
    case UIKeyCommand.inputUpArrow:
      return .upArrow
    case UIKeyCommand.inputDownArrow:
      return .downArrow
    case UIKeyCommand.inputRightArrow:
      return .rightArrow
    case UIKeyCommand.inputLeftArrow:
      return .leftArrow
    case "\t":
      return .tab
    case UIKeyCommand.inputDelete:
      return .forwardDelete
    case UIKeyCommand.inputHome:
      return .home
    case UIKeyCommand.inputEnd:
      return .end
    case UIKeyCommand.inputPageUp:
      return .pageUp
    case UIKeyCommand.inputPageDown:
      return .pageDown
    default:
      return .character(input)
    }
  }
}

enum TerminalInputSequence {
  /// Terminal Enter is carriage return. Sending line feed instead is Ctrl+J,
  /// which raw-mode TUIs may interpret as the literal J key.
  static let carriageReturn = "\r"

  static func normalizingReturn(_ input: String) -> String {
    switch input {
    case "\n", "\r\n":
      return carriageReturn
    default:
      return input
    }
  }
}

final class GhosttyTerminalInputField: UITextField {
  var onDeleteBackward: (() -> Void)?
  var onInsert: ((String) -> Void)?

  static let hardwareKeyCommands = TerminalHardwareKeyEncoder.makeKeyCommands(
    action: #selector(handleHardwareKeyCommand(_:))
  )

  override var keyCommands: [UIKeyCommand]? {
    Self.hardwareKeyCommands
  }

  override func deleteBackward() {
    // Text in the field is mirrored to the PTY, so its deletion arrives as a field change;
    // only a Backspace with nothing left to delete is sent here.
    let wasEmpty = (text ?? "").isEmpty && markedTextRange == nil
    super.deleteBackward()
    if wasEmpty {
      onDeleteBackward?()
    }
  }

  @objc
  func handleHardwareKeyCommand(_ command: UIKeyCommand) {
    guard let input = command.input else { return }
    guard let sequence = TerminalHardwareKeyEncoder.sequence(
      input: input,
      modifiers: command.modifierFlags
    ) else { return }
    onInsert?(sequence)
  }
}

enum TerminalAppearanceScheme: String {
  case light
  case dark

  init(value: String) {
    self = TerminalAppearanceScheme(rawValue: value) ?? .dark
  }

  var ghosttyColorScheme: ghostty_color_scheme_e {
    switch self {
    case .light:
      return GHOSTTY_COLOR_SCHEME_LIGHT
    case .dark:
      return GHOSTTY_COLOR_SCHEME_DARK
    }
  }
}

extension UIColor {
  convenience init(hexString: String) {
    let sanitized = hexString.replacingOccurrences(of: "#", with: "")
    let value = Int(sanitized, radix: 16) ?? 0
    self.init(
      red: CGFloat((value >> 16) & 0xFF) / 255,
      green: CGFloat((value >> 8) & 0xFF) / 255,
      blue: CGFloat(value & 0xFF) / 255,
      alpha: 1
    )
  }
}

@MainActor final class ConvergenceDisplayLinkProxy: NSObject {
  weak var target: GoatTerminalCoreView?

  init(target: GoatTerminalCoreView) {
    self.target = target
  }

  @objc
  func handleTick(_ displayLink: CADisplayLink) {
    guard let target else {
      displayLink.invalidate()
      return
    }
    target.handleConvergenceDisplayLinkTick(displayLink)
  }
}

#endif
