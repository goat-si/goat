import Foundation

/// Scans for patterns that ran out of ICU's backtracking stack on a long line. Each greedy \s* or [^"]* iteration kept a
/// backtrack state (possessive forms keep them too), and past ICU's limit a match fails with an internal error, which
/// NSRegularExpression reports as no match: a fence info string or a sequence line of 200,000 characters lost its title or
/// its message. Each scan returns what its pattern matched, in one pass. \s is ICU's (the White_Space property); ICU's
/// '.' and '$' treat U+000A to U+000D, U+0085, U+2028 and U+2029 as line terminators.
enum RichLineScanners {
    static func isSpace(_ scalar: Unicode.Scalar) -> Bool { scalar.properties.isWhitespace }

    static func isLineTerminator(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.value {
        case 0x0A...0x0D, 0x85, 0x2028, 0x2029: return true
        default: return false
        }
    }

    private static func string(_ scalars: ArraySlice<Unicode.Scalar>) -> String {
        var view = String.UnicodeScalarView()
        view.append(contentsOf: scalars)
        return String(view)
    }

    /// The value of the leftmost (?i)(?:^|\s)title=(?:"([^"]*)"|'([^']*)'|(\S+)) match, or with quotedMayBeEmpty false
    /// of the same pattern with [^"]+ and [^']+. An attempt that reaches the value always matches (a quote with no
    /// usable closing quote falls through to \S+, which takes the quote itself), so the scan stops at the first one.
    static func fenceTitle(in text: String, quotedMayBeEmpty: Bool, counter: inout MarkdownScanCounter) -> String? {
        let scalars = Array(text.unicodeScalars)
        let name = Array("title=".unicodeScalars)
        func valueAfterName(at start: Int) -> String? {
            guard start + name.count <= scalars.count else { return nil }
            for offset in name.indices {
                let scalar = scalars[start + offset], expected = name[offset]
                // ICU's case-insensitive match: only ASCII capitals fold to these letters one to one.
                guard scalar == expected || (("A"..."Z").contains(scalar) && scalar.value + 32 == expected.value) else { return nil }
            }
            let value = start + name.count
            guard value < scalars.count else { return nil }
            let first = scalars[value]
            if first == "\"" || first == "'" {
                var close = value + 1
                while close < scalars.count, scalars[close] != first { close += 1; counter.steps += 1 }
                if close < scalars.count, quotedMayBeEmpty || close > value + 1 { return string(scalars[(value + 1)..<close]) }
            }
            var end = value
            while end < scalars.count, !isSpace(scalars[end]) { end += 1; counter.steps += 1 }
            return end > value ? string(scalars[value..<end]) : nil
        }
        if let value = valueAfterName(at: 0) { return value }
        for index in scalars.indices {
            counter.steps += 1
            if isSpace(scalars[index]), let value = valueAfterName(at: index + 1) { return value }
        }
        return nil
    }

    /// The four captures of ^([^:\-\s]+)\s*(-->>|->>|-->|->)\s*([^:\-\s]+)\s*:\s*(.+)$ . Every step but the arrow and
    /// the label has one length that can work (a shorter run leaves a character the next step cannot take); the arrows are
    /// tried in the pattern's order, and the label is the last \s* length from which .+ reaches the end.
    static func sequenceMessage(in line: String, counter: inout MarkdownScanCounter)
        -> (sender: String, arrow: String, receiver: String, label: String)? {
        let scalars = Array(line.unicodeScalars), count = scalars.count
        func isName(_ scalar: Unicode.Scalar) -> Bool { scalar != ":" && scalar != "-" && !isSpace(scalar) }
        func run(from start: Int, while accepts: (Unicode.Scalar) -> Bool) -> Int {
            var end = start
            while end < count, accepts(scalars[end]) { end += 1; counter.steps += 1 }
            return end
        }
        // ICU's $ without multiline: the end, or before a line terminator (CR LF as one) that ends the input.
        func isEnd(_ position: Int) -> Bool {
            if position == count { return true }
            guard isLineTerminator(scalars[position]) else { return false }
            return position == count - 1 || (scalars[position] == "\r" && position == count - 2 && scalars[count - 1] == "\n")
        }
        func label(from start: Int) -> Range<Int>? {
            let spacesEnd = run(from: start, while: isSpace)
            // .+ from p runs to the first line terminator at or after p; $ can hold only there.
            var terminator = run(from: spacesEnd, while: { !isLineTerminator($0) })
            var position = spacesEnd
            while position >= start {
                counter.steps += 1
                if position < spacesEnd, isLineTerminator(scalars[position]) { terminator = position }
                if terminator > position, isEnd(terminator) { return position..<terminator }
                position -= 1
            }
            return nil
        }
        let senderEnd = run(from: 0, while: isName)
        guard senderEnd > 0 else { return nil }
        let arrowStart = run(from: senderEnd, while: isSpace)
        for arrow in ["-->>", "->>", "-->", "->"] {
            let arrowScalars = Array(arrow.unicodeScalars)
            guard arrowStart + arrowScalars.count <= count,
                  scalars[arrowStart..<(arrowStart + arrowScalars.count)].elementsEqual(arrowScalars) else { continue }
            let receiverStart = run(from: arrowStart + arrowScalars.count, while: isSpace)
            let receiverEnd = run(from: receiverStart, while: isName)
            guard receiverEnd > receiverStart else { continue }
            let colon = run(from: receiverEnd, while: isSpace)
            guard colon < count, scalars[colon] == ":", let label = label(from: colon + 1) else { continue }
            return (string(scalars[..<senderEnd]), arrow, string(scalars[receiverStart..<receiverEnd]), string(scalars[label]))
        }
        return nil
    }
}

