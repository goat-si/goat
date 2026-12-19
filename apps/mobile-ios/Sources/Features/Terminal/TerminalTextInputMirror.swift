import Foundation

/// Keeps the PTY in step with the hidden text field the software keyboard types into.
///
/// CJK keyboards edit text they already inserted: the iOS Korean keyboard replaces the previous
/// syllable in place (ㅎ, then 하, then 한) and Japanese or Chinese keyboards revise marked text.
/// The field therefore has to keep that text, and the terminal receives each edit as one DEL per
/// Unicode scalar the PTY must lose followed by the new tail, so the shell line matches the field.
struct TerminalTextInputMirror {
  static let delete = "\u{7F}"

  /// Field text the PTY already holds.
  private(set) var mirrored = ""

  /// The field now reads `text`; returns the bytes that bring the PTY to the same text.
  mutating func update(to text: String) -> String {
    let old = Array(mirrored.unicodeScalars)
    let new = Array(text.unicodeScalars)
    var common = 0
    while common < old.count, common < new.count, old[common] == new[common] {
      common += 1
    }
    mirrored = text
    var output = String(repeating: Self.delete, count: old.count - common)
    output.unicodeScalars.append(contentsOf: new[common...])
    return output
  }

  /// The text the field should keep once nothing is composing: its last character, so a keyboard
  /// that combines with the previous syllable still sees it. Nil when the field already holds only that.
  static func retainedContext(of text: String) -> String? {
    guard text.count > 1, let last = text.last else { return nil }
    return String(last)
  }

  /// The field was reset (Return, a hardware key, focus loss) or trimmed to `text` without the PTY changing.
  mutating func reset(to text: String = "") {
    mirrored = text
  }

  /// Commits any pending field delta (e.g. active Korean/CJK IME composition not yet mirrored)
  /// before a hardware key, sticky toolbar key, paste, or Return, then clears the mirror context
  /// so subsequent typing starts cleanly without deleting across the inserted control/paste.
  mutating func flush(currentText: String) -> String {
    let pending = update(to: currentText)
    mirrored = ""
    return pending
  }
}
