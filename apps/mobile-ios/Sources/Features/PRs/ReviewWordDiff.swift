import Foundation

/// Word-level changed character ranges inside paired delete/add diff lines.
/// Parity port of Android `ReviewWordDiff.kt` (anchor: `reviewWordDiffs.ts:16-168`).
public enum ReviewWordDiff {
    private static let maxLineLength = 1_000

    public static func ranges(oldText: String, newText: String) -> (old: [Range<Int>], new: [Range<Int>]) {
        let oldLine = stripOneTrailingNewline(oldText)
        let newLine = stripOneTrailingNewline(newText)
        if oldLine.count > maxLineLength || newLine.count > maxLineLength || (oldLine.isEmpty && newLine.isEmpty) {
            return ([], [])
        }
        let operations = diffTokens(tokenize(oldLine), tokenize(newLine))
        if operations.isEmpty { return ([], []) }
        var deletion: [Span] = []
        var addition: [Span] = []
        for (index, op) in operations.enumerated() {
            let isLast = index == operations.count - 1
            if !op.added && !op.removed {
                pushOrJoin(&deletion, value: op.value, neutral: true, isLast: isLast)
                pushOrJoin(&addition, value: op.value, neutral: true, isLast: isLast)
            } else if op.removed {
                pushOrJoin(&deletion, value: op.value, neutral: false, isLast: isLast)
            } else {
                pushOrJoin(&addition, value: op.value, neutral: false, isLast: isLast)
            }
        }
        return (spansToRanges(deletion), spansToRanges(addition))
    }

    /// Computes per-line intraline highlight ranges for a hunk by pairing consecutive `.remove`/`.add` runs.
    public static func hunkHighlights(lines: [DiffLineItem]) -> [Int: [Range<Int>]] {
        var result: [Int: [Range<Int>]] = [:]
        var i = 0
        while i < lines.count {
            guard lines[i].kind == .deletion else {
                i += 1
                continue
            }
            let delStart = i
            while i < lines.count && lines[i].kind == .deletion { i += 1 }
            let delEnd = i
            let addStart = i
            while i < lines.count && lines[i].kind == .addition { i += 1 }
            let addEnd = i
            let pairCount = min(delEnd - delStart, addEnd - addStart)
            for offset in 0..<pairCount {
                let delIdx = delStart + offset
                let addIdx = addStart + offset
                let (oldRanges, newRanges) = ranges(oldText: lines[delIdx].content, newText: lines[addIdx].content)
                if !oldRanges.isEmpty { result[delIdx] = oldRanges }
                if !newRanges.isEmpty { result[addIdx] = newRanges }
            }
        }
        return result
    }

    private struct Span {
        let neutral: Bool
        var value: String
    }

    private struct Operation {
        var value: String
        let added: Bool
        let removed: Bool
    }

    private static func stripOneTrailingNewline(_ text: String) -> String {
        // In Swift, "\r\n" is a single Character (Extended Grapheme Cluster), so dropLast() drops the entire CRLF once.
        if text.hasSuffix("\r\n") || text.hasSuffix("\n") { return String(text.dropLast()) }
        return text
    }

    private static func pushOrJoin(_ spans: inout [Span], value: String, neutral: Bool, isLast: Bool) {
        guard !spans.isEmpty, !isLast else {
            spans.append(Span(neutral: neutral, value: value))
            return
        }
        let lastNeutral = spans[spans.count - 1].neutral
        if neutral == lastNeutral || (neutral && value.count == 1 && !lastNeutral) {
            spans[spans.count - 1].value += value
        } else {
            spans.append(Span(neutral: neutral, value: value))
        }
    }

    private static func spansToRanges(_ spans: [Span]) -> [Range<Int>] {
        var ranges: [Range<Int>] = []
        var offset = 0
        for span in spans {
            let length = span.value.count
            let next = offset + length
            if !span.neutral && length > 0 {
                ranges.append(offset..<next)
            }
            offset = next
        }
        return mergeNearby(ranges)
    }

    private static func mergeNearby(_ ranges: [Range<Int>]) -> [Range<Int>] {
        guard ranges.count > 1 else { return ranges }
        var merged: [Range<Int>] = []
        for range in ranges {
            if let last = merged.last, range.lowerBound - last.upperBound <= 1 {
                merged[merged.count - 1] = last.lowerBound..<range.upperBound
            } else {
                merged.append(range)
            }
        }
        return merged
    }

    private static func tokenize(_ value: String) -> [String] {
        var tokens: [String] = []
        let chars = Array(value)
        var i = 0
        while i < chars.count {
            let start = i
            let ch = chars[i]
            i += 1
            if ch == "\n" || ch == "\r" || ch == "\r\n" {
                if ch == "\r", i < chars.count, chars[i] == "\n" { i += 1 }
            } else if isWordChar(ch) {
                while i < chars.count && isWordChar(chars[i]) { i += 1 }
            } else if isInlineWhitespace(ch) {
                while i < chars.count && isInlineWhitespace(chars[i]) { i += 1 }
            }
            tokens.append(String(chars[start..<i]))
        }
        return tokens
    }

    private static func isWordChar(_ ch: Character) -> Bool {
        guard let scalar = ch.unicodeScalars.first, ch.unicodeScalars.count == 1 else { return false }
        let v = scalar.value
        if (0x61...0x7A).contains(v) || (0x41...0x5A).contains(v) || (0x30...0x39).contains(v) { return true }
        if v == 0x5F || v == 0x00AD { return true }
        if (0x00C0...0x00D6).contains(v) || (0x00D8...0x00F6).contains(v) { return true }
        if (0x00F8...0x02C6).contains(v) || (0x02C8...0x02D7).contains(v) || (0x02DE...0x02FF).contains(v) { return true }
        if (0x1E00...0x1EFF).contains(v) { return true }
        return false
    }

    private static func isInlineWhitespace(_ ch: Character) -> Bool {
        if ch == "\n" || ch == "\r" { return false }
        return ch.isWhitespace
    }

    private static func diffTokens(_ oldTokens: [String], _ newTokens: [String]) -> [Operation] {
        let oldCount = oldTokens.count
        let newCount = newTokens.count
        var scores = Array(repeating: Array(repeating: 0, count: newCount + 1), count: oldCount + 1)
        if oldCount > 0 && newCount > 0 {
            for oi in stride(from: oldCount - 1, through: 0, by: -1) {
                for ni in stride(from: newCount - 1, through: 0, by: -1) {
                    if oldTokens[oi] == newTokens[ni] {
                        scores[oi][ni] = scores[oi + 1][ni + 1] + 1
                    } else {
                        scores[oi][ni] = max(scores[oi + 1][ni], scores[oi][ni + 1])
                    }
                }
            }
        }
        var ops: [Operation] = []
        func emit(_ value: String, added: Bool, removed: Bool) {
            if let last = ops.last, last.added == added && last.removed == removed {
                ops[ops.count - 1].value += value
            } else {
                ops.append(Operation(value: value, added: added, removed: removed))
            }
        }
        var oi = 0
        var ni = 0
        while oi < oldCount && ni < newCount {
            if oldTokens[oi] == newTokens[ni] {
                emit(oldTokens[oi], added: false, removed: false)
                oi += 1
                ni += 1
            } else if scores[oi + 1][ni] >= scores[oi][ni + 1] {
                emit(oldTokens[oi], added: false, removed: true)
                oi += 1
            } else {
                emit(newTokens[ni], added: true, removed: false)
                ni += 1
            }
        }
        while oi < oldCount {
            emit(oldTokens[oi], added: false, removed: true)
            oi += 1
        }
        while ni < newCount {
            emit(newTokens[ni], added: true, removed: false)
            ni += 1
        }
        return ops
    }
}
