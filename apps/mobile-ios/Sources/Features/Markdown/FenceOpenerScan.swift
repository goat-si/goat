import Foundation

/// A forward scan of the same UTF-16 fence runs used by the RN fence opener.
/// Callers choose indentation and forbidden info characters to retain their own parsing rules.
enum FenceOpenerScan {
    enum Indent {
        case threeSpaces, quoteIndent, spaces, threeWhitespace
    }

    struct Opener {
        let marker: Character
        let length: Int
        let fence: String
        let info: String
    }

    static func isJSTrimEmpty(_ text: String) -> Bool {
        text.utf16.allSatisfy { unit in
            switch unit {
            case 0x0009...0x000d, 0x0020, 0x00a0, 0x1680, 0x2000...0x200a,
                 0x2028, 0x2029, 0x202f, 0x205f, 0x3000, 0xfeff: return true
            default: return false
            }
        }
    }

    static func parse(_ line: String, indent: Indent, forbidden: String = "") -> Opener? {
        let units = Array(line.utf16)
        var i = 0
        while i < units.count {
            let c = units[i]
            let allowed: Bool
            switch indent {
            case .threeSpaces: allowed = c == 0x20 && i < 3
            case .quoteIndent: allowed = c == 0x20 || c == 0x09 || c == 0x3e
            case .spaces: allowed = c == 0x20
            case .threeWhitespace:
                allowed = i < 3 && UnicodeScalar(c).map { CharacterSet.whitespacesAndNewlines.contains($0) } == true
            }
            if !allowed { break }
            i += 1
        }
        guard i < units.count, units[i] == 0x60 || units[i] == 0x7e else { return nil }
        let marker = units[i]
        let start = i
        while i < units.count && units[i] == marker { i += 1 }
        let length = i - start
        guard length >= 3 else { return nil }
        let forbiddenUnits = Set(forbidden.utf16)
        if !forbiddenUnits.isEmpty {
            for unit in units[i...] where forbiddenUnits.contains(unit) { return nil }
        }
        return Opener(marker: marker == 0x60 ? "`" : "~", length: length,
                      fence: String(repeating: marker == 0x60 ? "`" : "~", count: length),
                      info: String(decoding: units[i...], as: UTF16.self))
    }
}
