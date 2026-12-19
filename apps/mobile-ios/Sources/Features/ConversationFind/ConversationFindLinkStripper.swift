import Foundation

/// RN's image and link strip for Find (`conversationFindMatches.ts:41-42`):
/// `/!\[([^\]]*)\]\([^)]*\)/g` then `/\[([^\]]+)\]\([^)]*\)/g`, each replaced by its label. The patterns have one way to
/// match at a start: the label runs to the first `]`, a `(` must follow, and the target runs to the first `)`. The scan
/// works on UTF-16 code units, the unit the patterns match, and counts the code units it reads.
/// The patterns rescan from every start, so a long line of unmatched `[` or `![` cost time quadratic in its length
/// (P19G-03). Here one backward pass records the next `]` and `)` after each position, and each start is a lookup.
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
        // The first ']' and ')' at or after each position; `count` when there is none.
        var nextCloseBracket = [Int](repeating: count, count: count + 1)
        var nextCloseParen = [Int](repeating: count, count: count + 1)
        var position = count - 1
        while position >= 0 {
            reads += 1
            let unit = units[position]
            nextCloseBracket[position] = unit == closeBracket ? position : nextCloseBracket[position + 1]
            nextCloseParen[position] = unit == closeParen ? position : nextCloseParen[position + 1]
            position -= 1
        }
        var output: [UInt16] = []
        output.reserveCapacity(count)
        var index = 0
        while index < count {
            reads += 1
            if index + opener.count <= count, units[index] == opener[0], opener.count == 1 || units[index + 1] == opener[1] {
                let labelStart = index + opener.count
                let labelEnd = nextCloseBracket[labelStart]
                if labelEnd < count, labelEnd - labelStart >= minimumLabel,
                   labelEnd + 1 < count, units[labelEnd + 1] == openParen {
                    reads += 1
                    let targetEnd = nextCloseParen[labelEnd + 2]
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
