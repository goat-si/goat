import Foundation

/// A key the terminal maps from a hardware keyboard. GoatTerminalView translates UIKit's
/// key-command inputs into this, so the byte mapping compiles and is tested without UIKit.
enum TerminalHardwareKey: Equatable {
  case escape
  case upArrow
  case downArrow
  case leftArrow
  case rightArrow
  case tab
  case forwardDelete
  case home
  case end
  case pageUp
  case pageDown
  case character(String)
}

struct TerminalHardwareKeyModifiers: OptionSet {
  let rawValue: Int

  static let shift = TerminalHardwareKeyModifiers(rawValue: 1 << 0)
  static let control = TerminalHardwareKeyModifiers(rawValue: 1 << 1)
  static let alternate = TerminalHardwareKeyModifiers(rawValue: 1 << 2)
}

/// The bytes the PTY receives for a hardware key press (xterm-compatible).
enum TerminalHardwareKeyMap {
  /// Characters registered with Control and with Control+Shift.
  static let controlInputs = "abcdefghijklmnopqrstuvwxyz@[\\]^_-? "
  /// Characters registered with Option (Meta).
  static let metaInputs = "abcdefghijklmnopqrstuvwxyz0123456789`-=[]\\;',./"
  /// Characters registered with Option+Shift; they send ESC and the uppercase letter.
  static let metaShiftInputs = "abcdefghijklmnopqrstuvwxyz"

  /// Every character chord GoatTerminalView registers as a key command, with its modifiers.
  static let characterChords: [(characters: String, modifiers: TerminalHardwareKeyModifiers)] = [
    (controlInputs, .control),
    (controlInputs, [.control, .shift]),
    (metaInputs, .alternate),
    (metaShiftInputs, [.alternate, .shift]),
    // Control+Option sends ESC and the control byte.
    (controlInputs, [.control, .alternate]),
  ]

  static func sequence(for key: TerminalHardwareKey, modifiers: TerminalHardwareKeyModifiers) -> String? {
    switch key {
    case .escape:
      return "\u{1B}"
    case .upArrow:
      return "\u{1B}[A"
    case .downArrow:
      return "\u{1B}[B"
    case .rightArrow:
      return "\u{1B}[C"
    case .leftArrow:
      return "\u{1B}[D"
    case .tab:
      return modifiers.contains(.shift) ? "\u{1B}[Z" : "\t"
    case .forwardDelete:
      return "\u{1B}[3~"
    case .home:
      return "\u{1B}[H"
    case .end:
      return "\u{1B}[F"
    case .pageUp:
      return "\u{1B}[5~"
    case .pageDown:
      return "\u{1B}[6~"
    case .character(let input):
      let base: String?
      if modifiers.contains(.control) {
        base = input.lowercased().unicodeScalars.first.flatMap(controlSequence(for:))
      } else if modifiers.contains(.alternate) {
        base = modifiers.contains(.shift) ? input.uppercased() : input
      } else {
        base = nil
      }
      guard let base, !base.isEmpty else { return nil }
      // Meta sends escape: Option prefixes ESC to what the key would send otherwise.
      return modifiers.contains(.alternate) ? "\u{1B}" + base : base
    }
  }

  private static func controlSequence(for scalar: Unicode.Scalar) -> String? {
    switch scalar {
    case "a"..."z":
      return UnicodeScalar(scalar.value - 96).map(String.init)
    case " ", "@":
      return "\u{00}"
    case "[":
      return "\u{1B}"
    case "\\":
      return "\u{1C}"
    case "]":
      return "\u{1D}"
    case "^":
      return "\u{1E}"
    case "_", "-":
      return "\u{1F}"
    case "?":
      return "\u{7F}"
    default:
      return nil
    }
  }
}
