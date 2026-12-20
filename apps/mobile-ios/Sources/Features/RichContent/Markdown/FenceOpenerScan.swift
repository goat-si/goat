import Foundation

/// Scan ASCII markers by scalar. A combining mark after a marker belongs to the info string.
/// Callers choose indentation and forbidden info characters to retain their own parsing rules.
enum FenceOpenerScan {
    enum Indent {
        case threeSpaces, threeWhitespace
    }

    struct Opener {
        let marker: Character
        let length: Int
        var fence: String { String(repeating: String(marker), count: length) }
        let info: String

        func closes(marker expected: Character, length minimum: Int) -> Bool {
            marker == expected && length >= minimum && info.utf8.allSatisfy { $0 == 32 || $0 == 9 }
        }

        var hasInvalidBacktickInfo: Bool {
            marker == "`" && info.utf8.contains(0x60)
        }
    }

    /// Strip quote prefixes one level at a time. A fence cannot span the end of its quote.
    static func quotedLine(_ line: String) -> (depth: Int, content: String) {
        var rest = line[...]
        var depth = 0
        while true {
            let spaces = rest.prefix(3).prefix { $0 == " " }.count
            let candidate = rest.dropFirst(spaces)
            guard candidate.first == ">" else { return (depth, depth == 0 ? line : String(rest)) }
            depth += 1
            rest = candidate.dropFirst()
            if rest.first == " " || rest.first == "\t" { rest = rest.dropFirst() }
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
