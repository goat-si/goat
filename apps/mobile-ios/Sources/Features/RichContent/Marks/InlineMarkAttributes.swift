import Foundation

/// The "{rank=1 tone=good}" behind a label (Android InlineMarkAttributes.kt).
struct InlineMarkAttributes {
    private(set) var end: Int
    private(set) var mark = InlineMark()
    /// They set a rank or a tone, or try to, so they can only belong to a mark.
    private(set) var isRecognized = false
    /// The end of a live source cuts them off.
    private(set) var isCutOff = false

    private init(end: Int) { self.end = end }

    init(_ bytes: [UInt8], at start: Int, before end: Int, isLive: Bool) {
        self = Self.read(bytes, at: start, before: end, isLive: isLive)
    }

    /// Braces that hold prose stay in the text: more than one word without a value, or one next to other names. Such braces,
    /// and braces that never close, lose only a valid rank and tone they start with.
    private static func read(_ bytes: [UInt8], at start: Int, before end: Int, isLive: Bool) -> InlineMarkAttributes {
        let nothing = InlineMarkAttributes(end: start)
        let isSpaced = start < end && bytes[start] == 0x20
        let brace = isSpaced ? start + 1 : start
        guard brace < end else {
            var cutOff = InlineMarkAttributes(end: end)
            cutOff.isCutOff = isLive
            return isLive ? cutOff : nothing
        }
        guard bytes[brace] == 0x7B else { return nothing }

        // All of the braces, and the valid rank and tone they start with.
        var all = nothing, lead = nothing
        var names = 0, words = 0
        var isClosed = false
        var index = brace + 1
        func skip(while matches: (UInt8) -> Bool) { while index < end, matches(bytes[index]) { index += 1 } }
        while true {
            skip(while: isGap)
            guard index < end, !isStop(bytes[index]) else {
                isClosed = index < end && bytes[index] == 0x7D
                break
            }
            if isSeparator(bytes[index]) { index += 1; continue }
            let nameStart = index
            skip { !isGap($0) && !isStop($0) && !isSeparator($0) }
            let name = String(decoding: bytes[nameStart..<index], as: UTF8.self).lowercased()
            skip { $0 == 0x20 }
            guard index < end, isSeparator(bytes[index]) else {
                // ".class" and "#id" are attributes too.
                if bytes[nameStart] != 0x2E, bytes[nameStart] != 0x23 { words += 1 }
                // A word at the very end may still turn into a name.
                if words > 1, index < end { break }
                continue
            }
            names += 1
            index += 1
            skip { $0 == 0x20 }
            let value = readValue(bytes, at: &index, before: end)
            let isValid: Bool
            switch name {
            case "rank":
                // "01" and "+1" are numbers too.
                let rank = UInt8(value).flatMap { (1...3).contains($0) ? Int($0) : nil }
                if let rank { all.mark.rank = rank }
                isValid = rank != nil
            case "tone":
                let tone = InlineMark.Tone(name: value)
                if let tone { all.mark.tone = tone }
                isValid = tone != nil
            default: continue
            }
            all.isRecognized = true
            if isValid, words == 0 { lead = all; lead.end = index }
        }
        if isClosed {
            if isSpaced ? all.isRecognized && words == 0 : words == 0 || names == 0 || lead.isRecognized {
                all.end = index + 1
                return all
            }
        } else if isLive, index == end {
            let written = String(decoding: bytes[(brace + 1)..<end].drop { isGap($0) && $0 != 0x2C }, as: UTF8.self)
            if !isSpaced || ["rank", "tone"].contains(where: { $0.hasPrefix(written) || written.hasPrefix($0) }) {
                all.end = end
                all.isCutOff = true
                return all
            }
        }
        return isSpaced ? nothing : lead
    }

    /// A bare value, or one in quotes. A quote nothing closes is dropped.
    private static func readValue(_ bytes: [UInt8], at index: inout Int, before end: Int) -> String {
        var start = index
        while index < end, !isGap(bytes[index]), !isStop(bytes[index]) { index += 1 }
        var stop = index
        if start < end, bytes[start] == 0x22 || bytes[start] == 0x27 {
            let quote = bytes[start]
            start += 1
            var close = start
            while close < end, bytes[close] != quote, ![0x7B, 0x7D, 0x0A].contains(bytes[close]) { close += 1 }
            if close < end, bytes[close] == quote {
                stop = close
                index = close + 1
            }
        }
        return String(decoding: bytes[start..<max(start, stop)], as: UTF8.self).trimmingCharacters(in: .whitespaces)
    }

    private static func isGap(_ byte: UInt8) -> Bool { byte == 0x20 || byte == 0x09 || byte == 0x0A || byte == 0x0D || byte == 0x2C }
    private static func isSeparator(_ byte: UInt8) -> Bool { byte == 0x3D || byte == 0x3A }
    /// Braces, brackets, and the blank that stands for code, a formula or a link.
    private static func isStop(_ byte: UInt8) -> Bool { byte == 0x7B || byte == 0x7D || byte == 0x5B || byte == 0x5D || byte == 0 }
}
