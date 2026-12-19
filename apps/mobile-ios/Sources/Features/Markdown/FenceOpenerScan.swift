import Foundation

/// Scan ASCII markers by scalar. A combining mark after a marker belongs to the info string.
/// Callers choose indentation and forbidden info characters to retain their own parsing rules.
enum FenceOpenerScan {
    enum Indent {
        case threeSpaces, quoteIndent, spaces, threeWhitespace
    }

    struct Opener {
        let marker: Character
        let length: Int
        var fence: String { String(repeating: String(marker), count: length) }
        let info: String

        var hasInvalidBacktickInfo: Bool {
            marker == "`" && info.utf8.contains(0x60)
        }
    }

    static func parse(_ line: String, indent: Indent, forbidden: String = "") -> Opener? {
        let scalars = line.unicodeScalars
        var cursor = scalars.startIndex
        var leading = 0
        while cursor != scalars.endIndex {
            let scalar = scalars[cursor]
            let allowed: Bool
            switch indent {
            case .threeSpaces: allowed = scalar == " " && leading < 3
            case .quoteIndent: allowed = scalar == " " || scalar == "\t" || scalar == ">"
            case .spaces: allowed = scalar == " "
            case .threeWhitespace: allowed = leading < 3 && isJSWhitespace(scalar)
            }
            if !allowed { break }
            leading += 1
            scalars.formIndex(after: &cursor)
        }
        guard cursor != scalars.endIndex else { return nil }
        let marker = scalars[cursor]
        guard marker == "`" || marker == "~" else { return nil }
        var length = 0
        while cursor != scalars.endIndex, scalars[cursor] == marker {
            length += 1
            scalars.formIndex(after: &cursor)
        }
        guard length >= 3 else { return nil }
        let info = scalars[cursor...]
        if !forbidden.isEmpty, info.contains(where: { forbidden.unicodeScalars.contains($0) }) { return nil }
        return Opener(marker: Character(marker), length: length, info: String(info))
    }
}
