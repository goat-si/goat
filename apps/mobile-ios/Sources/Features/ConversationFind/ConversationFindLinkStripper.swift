import Foundation

/// RN's image and link strip for Find (`conversationFindMatches.ts:41-42`):
/// `/!\[([^\]]*)\]\([^)]*\)/g` then `/\[([^\]]+)\]\([^)]*\)/g`, each replaced by its label. The patterns have one way to
/// match at a start: the label runs to the first `]`, a `(` must follow, and the target runs to the first `)`. The scan
/// works on UTF-16 code units, the unit the patterns match, and counts the code units it reads.
enum ConversationFindLinkStripper {
    private static let bang = UInt16(UInt8(ascii: "!"))
    private static let openBracket = UInt16(UInt8(ascii: "["))
    private static let closeBracket = UInt16(UInt8(ascii: "]"))
    private static let openParen = UInt16(UInt8(ascii: "("))
    private static let closeParen = UInt16(UInt8(ascii: ")"))

    /// `![label](target)` becomes `label` (the label may be empty).
    static func stripImages(_ text: String, reads: inout Int) -> String {
        strip(text, opener: [bang, openBracket], minimumLabel: 0, reads: &reads)
    }

    /// `[label](target)` becomes `label` (the label is not empty).
    static func stripLinks(_ text: String, reads: inout Int) -> String {
        strip(text, opener: [openBracket], minimumLabel: 1, reads: &reads)
    }

    private static func strip(_ text: String, opener: [UInt16], minimumLabel: Int, reads: inout Int) -> String {
        let units = Array(text.utf16)
        let count = units.count
        var output: [UInt16] = []
        output.reserveCapacity(count)
        var index = 0
        while index < count {
            reads += 1
            if index + opener.count <= count, units[index] == opener[0], opener.count == 1 || units[index + 1] == opener[1] {
                let labelStart = index + opener.count
                var labelEnd = labelStart
                while labelEnd < count {
                    reads += 1
                    if units[labelEnd] == closeBracket { break }
                    labelEnd += 1
                }
                if labelEnd < count, labelEnd - labelStart >= minimumLabel,
                   labelEnd + 1 < count, units[labelEnd + 1] == openParen {
                    var targetEnd = labelEnd + 2
                    while targetEnd < count {
                        reads += 1
                        if units[targetEnd] == closeParen { break }
                        targetEnd += 1
                    }
                    if targetEnd < count {
                        output.append(contentsOf: units[labelStart..<labelEnd])
                        index = targetEnd + 1
                        continue
                    }
                }
            }
            output.append(units[index])
            index += 1
        }
        return String(decoding: output, as: UTF16.self)
    }
}
