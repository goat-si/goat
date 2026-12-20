import Foundation

/// GenUI cards (and UTF-8 source bytes) a message may still render; the rest stay code blocks (RN `GenUiBudget`).
struct GenUiBudget: Equatable {
    var cards: Int
    var bytes: Int
    static let maxCardsPerMessage = 8
    static let maxSourceBytesPerMessage = 262_144
    /// A whole message's budget.
    static let message = GenUiBudget(cards: maxCardsPerMessage, bytes: maxSourceBytesPerMessage)
    static let none = GenUiBudget(cards: 0, bytes: 0)
}

/// A piece of assistant markdown: text, or a GenUI card fence (RN `LiveVisualBlockSegment`, GenUI kinds). Offsets are UTF-16.
enum GenUiFenceSegment: Equatable {
    case markdown(String, sourceOffset: Int)
    case genui(code: String, language: String, title: String?, closed: Bool, isFinal: Bool, sourceOffset: Int)
}

/// The GenUI half of RN `apps/mobile/src/features/threads/liveVisualBlocks.ts`. Every other fence (live-html, chart-json and
/// plain code) is skipped whole, so a card example inside it stays text, as RN's splitter does.
/// Every scan here reads each UTF-16 unit of a line a bounded number of times. RN uses regular expressions
/// (liveVisualBlocks.ts:90-117, liveVisualFence.ts:17); ICU backtracks quadratically on the fence-opening one
/// (`^ {0,3}(\`{3,}|~{3,})([^\r\n]*)$` took 18.6 s for 20,000 backticks followed by \r and a character, parity pass 18).
enum GenUiFence {
    private static let backtick: UInt16 = 0x60, tilde: UInt16 = 0x7E, space: UInt16 = 0x20, tab: UInt16 = 0x09
    private static let carriageReturn: UInt16 = 0x0D, lineFeed: UInt16 = 0x0A

    struct OpeningFence: Equatable {
        let char: UInt16
        let length: Int
        /// Everything after the fence run, untrimmed (RN's `openMatch[2]`).
        let info: String
    }

    /// RN `/^ {0,3}(\`{3,}|~{3,})([^\r\n]*)$/` on one line: up to three spaces, a run of at least three backticks or
    /// tildes, then anything without \r or \n.
    static func openingFence(_ line: String, counter: inout ScanCounter) -> OpeningFence? {
        let units = Array(line.utf16)
        var index = 0
        while index < units.count, index < 3, units[index] == space { index += 1; counter.steps += 1 }
        guard index < units.count, units[index] == backtick || units[index] == tilde else { return nil }
        let char = units[index], start = index
        while index < units.count, units[index] == char { index += 1; counter.steps += 1 }
        guard index - start >= 3 else { return nil }
        for unit in units[index...] {
            counter.steps += 1
            if unit == carriageReturn || unit == lineFeed { return nil }
        }
        return OpeningFence(char: char, length: index - start, info: String(decoding: units[index...], as: UTF16.self))
    }

    /// RN `isClosingFenceLine`: up to three spaces, at least `minLength` of the fence character, then only spaces or tabs.
    static func isClosingFence(_ line: String, char: UInt16, minLength: Int, counter: inout ScanCounter) -> Bool {
        let units = Array(line.utf16)
        var index = 0
        while index < units.count, index < 3, units[index] == space { index += 1; counter.steps += 1 }
        let start = index
        while index < units.count, units[index] == char { index += 1; counter.steps += 1 }
        guard index - start >= minLength else { return false }
        for unit in units[index...] {
            counter.steps += 1
            if unit != space && unit != tab { return false }
        }
        return true
    }

    /// RN `parseLiveVisualFenceMeta(meta).title` (liveVisualFence.ts:17-23): the first `title=` (ASCII case-insensitive) at
    /// the start or after JavaScript whitespace, then a double-quoted value, a single-quoted value or the run of
    /// non-whitespace (an unclosed quote falls through to that run, as the regex's alternation does); trimmed, blank is none.
    static func title(fromMeta meta: String) -> String? {
        let scalars = Array(GenUiValidator.jsTrimmed(meta).unicodeScalars)
        let key = Array("title=".unicodeScalars)
        var index = 0
        while index + key.count <= scalars.count {
            defer { index += 1 }
            guard index == 0 || GenUiValidator.isJavaScriptWhitespace(scalars[index - 1]) else { continue }
            let candidate = scalars[index..<(index + key.count)]
            guard zip(candidate, key).allSatisfy({ pair in
                pair.0 == pair.1 || (pair.0.isASCII && Character(pair.0).lowercased() == String(pair.1))
            }) else { continue }
            let valueStart = index + key.count
            guard valueStart < scalars.count, !GenUiValidator.isJavaScriptWhitespace(scalars[valueStart]) else { continue }
            var value: ArraySlice<Unicode.Scalar>
            let quote = scalars[valueStart]
            if (quote == "\"" || quote == "'"),
               let close = scalars[(valueStart + 1)...].firstIndex(of: quote) {
                value = scalars[(valueStart + 1)..<close]
            } else {
                let end = scalars[valueStart...].firstIndex(where: GenUiValidator.isJavaScriptWhitespace) ?? scalars.count
                value = scalars[valueStart..<end]
            }
            var view = String.UnicodeScalarView()
            view.append(contentsOf: value)
            let title = GenUiValidator.jsTrimmed(String(view))
            return title.isEmpty ? nil : title
        }
        return nil
    }

    /// RN's quick check, on ASCII-lowercased bytes.
    private static func mentionsCard(_ markdown: String) -> Bool {
        let lower = GenUiValidator.asciiLowercasedBytes(markdown)
        return GenUiValidator.bytes(lower, contain: "genui") || GenUiValidator.bytes(lower, contain: "interactive-card")
    }

    /// RN `splitLiveVisualBlocks` for GenUI: cards within `budget`, in document order; a card over budget stays Markdown.
    static func split(_ markdown: String, streaming: Bool = false, budget: GenUiBudget = .message) -> [GenUiFenceSegment] {
        var counter = ScanCounter()
        return split(markdown, streaming: streaming, budget: budget, counter: &counter)
    }

    struct ScanCounter { var steps = 0 }

    static func split(_ markdown: String, streaming: Bool = false, budget: GenUiBudget = .message,
                      counter: inout ScanCounter) -> [GenUiFenceSegment] {
        let text = markdown as NSString
        counter.steps += text.length
        guard mentionsCard(markdown) else {
            return [.markdown(markdown, sourceOffset: 0)]
        }
        func line(at start: Int) -> (line: String, next: Int) {
            let newline = text.range(of: "\n", range: NSRange(location: start, length: text.length - start)).location
            let end = newline == NSNotFound ? text.length : newline
            counter.steps += end - start + 1
            // RN strips one trailing \r (liveVisualBlocks.ts:146), by UTF-16 unit.
            let length = end > start && text.character(at: end - 1) == carriageReturn ? end - start - 1 : end - start
            let line = text.substring(with: NSRange(location: start, length: length))
            return (line, newline == NSNotFound ? text.length : newline + 1)
        }
        var segments: [GenUiFenceSegment] = []
        var cursor = 0, markdownStart = 0, cards = 0, bytes = 0
        var outer: (char: UInt16, length: Int)?
        while cursor < text.length {
            let lineStart = cursor
            let (current, next) = line(at: cursor)
            if let fence = outer {
                if isClosingFence(current, char: fence.char, minLength: fence.length, counter: &counter) { outer = nil }
                cursor = next
                continue
            }
            guard let open = openingFence(current, counter: &counter) else {
                cursor = next
                continue
            }
            let fenceChar = open.char
            // JavaScript trim and `\s`, as RN (liveVisualBlocks.ts:166-174).
            let info = GenUiValidator.jsTrimmed(open.info)
            // By scalar: a backtick followed by a combining mark is one Character, but RN still sees the backtick.
            if fenceChar == backtick, info.unicodeScalars.contains("`") { cursor = next; continue }
            let scalars = info.unicodeScalars
            let firstSpace = scalars.firstIndex(where: GenUiValidator.isJavaScriptWhitespace)
            let language = GenUiValidator.asciiLowercased(String(firstSpace.map { scalars[..<$0] } ?? scalars[...]))
            guard language == "genui" || language == "interactive-card" else {
                outer = (fenceChar, open.length)
                cursor = next
                continue
            }
            let meta = firstSpace.map { String(scalars[scalars.index(after: $0)...]) } ?? ""
            let bodyStart = next
            var bodyEnd = text.length, scan = bodyStart, closed = false
            while scan < text.length {
                let (scanLine, scanNext) = line(at: scan)
                if isClosingFence(scanLine, char: fenceChar, minLength: open.length, counter: &counter) {
                    bodyEnd = scan
                    closed = true
                    scan = scanNext
                    break
                }
                scan = scanNext
            }
            if lineStart > markdownStart {
                segments.append(.markdown(text.substring(with: NSRange(location: markdownStart, length: lineStart - markdownStart)),
                                          sourceOffset: markdownStart))
            }
            // RN removes one trailing \r\n or \n (liveVisualBlocks.ts:214). Counted in UTF-16 units: in a Swift String \r\n is a
            // single Character, so removing two Characters would eat a body character.
            var bodyLength = bodyEnd - bodyStart
            if bodyLength > 0, text.character(at: bodyStart + bodyLength - 1) == 0x0A {
                bodyLength -= 1
                if bodyLength > 0, text.character(at: bodyStart + bodyLength - 1) == 0x0D { bodyLength -= 1 }
            }
            let body = text.substring(with: NSRange(location: bodyStart, length: bodyLength))
            let size = body.utf8.count
            if cards >= budget.cards || bytes + size > budget.bytes {
                segments.append(.markdown(text.substring(with: NSRange(location: lineStart, length: scan - lineStart)), sourceOffset: lineStart))
            } else {
                cards += 1
                bytes += size
                segments.append(.genui(code: body, language: language, title: title(fromMeta: meta), closed: closed,
                                       isFinal: closed || !streaming, sourceOffset: lineStart))
            }
            markdownStart = scan
            cursor = scan
        }
        if segments.isEmpty { return [.markdown(markdown, sourceOffset: 0)] }
        if markdownStart < text.length {
            segments.append(.markdown(text.substring(from: markdownStart), sourceOffset: markdownStart))
        }
        return segments
    }

    /// RN `genUiBudgetAfter`: what a later piece of the same message may still spend.
    static func budgetAfter(_ markdown: String, _ budget: GenUiBudget, streaming: Bool = false) -> GenUiBudget {
        var left = budget
        for case .genui(let code, _, _, _, _, _) in split(markdown, streaming: streaming, budget: budget) {
            left.cards -= 1
            left.bytes -= code.utf8.count
        }
        return left
    }

    /// RN `fencedCodeBlock`: a fallback fence the card source cannot close early.
    static func fencedCodeBlock(language: String, code: String) -> String {
        var longest = 0, run = 0
        // By scalar, as RN counts code units: a backtick with a combining mark still lengthens the run.
        for scalar in code.unicodeScalars {
            run = scalar == "`" ? run + 1 : 0
            longest = max(longest, run)
        }
        let fence = String(repeating: "`", count: max(3, longest + 1))
        // Unicode scalars, not Characters: \r\n is one Character and would pass a Character filter (RN liveVisualBlocks.ts:86).
        let info = String(String.UnicodeScalarView(language.unicodeScalars.filter { $0 != "`" && $0 != "\r" && $0 != "\n" }))
        return "\(fence)\(info)\n\(code)\n\(fence)"
    }
}
