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
enum GenUiFence {
    private static let quickCheck = try! NSRegularExpression(pattern: "genui|interactive-card", options: [.caseInsensitive])
    private static let fenceOpen = try! NSRegularExpression(pattern: #"^ {0,3}(`{3,}|~{3,})([^\r\n]*)$"#)
    private static let titleMeta = try! NSRegularExpression(pattern: #"(?:^|\s)title=(?:"([^"]*)"|'([^']*)'|(\S+))"#,
                                                            options: [.caseInsensitive])

    private static func isClosingFence(_ line: String, char: Character, minLength: Int) -> Bool {
        var index = line.startIndex
        var spaces = 0
        while index < line.endIndex, spaces < 3, line[index] == " " { index = line.index(after: index); spaces += 1 }
        var count = 0
        while index < line.endIndex, line[index] == char { index = line.index(after: index); count += 1 }
        guard count >= minLength else { return false }
        return line[index...].allSatisfy { $0 == " " || $0 == "\t" }
    }

    /// RN `parseLiveVisualFenceMeta(meta).title`: a quoted or bare `title=`, trimmed; blank is none.
    static func title(fromMeta meta: String) -> String? {
        let trimmed = GenUiValidator.jsTrimmed(meta)
        let source = trimmed as NSString
        guard let match = titleMeta.firstMatch(in: trimmed, range: NSRange(location: 0, length: source.length)) else { return nil }
        for group in 1...3 where match.range(at: group).location != NSNotFound {
            let title = GenUiValidator.jsTrimmed(source.substring(with: match.range(at: group)))
            return title.isEmpty ? nil : title
        }
        return nil
    }

    /// RN `splitLiveVisualBlocks` for GenUI: cards within `budget`, in document order; a card over budget stays Markdown.
    static func split(_ markdown: String, streaming: Bool = false, budget: GenUiBudget = .message) -> [GenUiFenceSegment] {
        let text = markdown as NSString
        guard quickCheck.firstMatch(in: markdown, range: NSRange(location: 0, length: text.length)) != nil else {
            return [.markdown(markdown, sourceOffset: 0)]
        }
        func line(at start: Int) -> (line: String, next: Int) {
            let newline = text.range(of: "\n", range: NSRange(location: start, length: text.length - start)).location
            let end = newline == NSNotFound ? text.length : newline
            var line = text.substring(with: NSRange(location: start, length: end - start))
            if line.hasSuffix("\r") { line.removeLast() }
            return (line, newline == NSNotFound ? text.length : newline + 1)
        }
        var segments: [GenUiFenceSegment] = []
        var cursor = 0, markdownStart = 0, cards = 0, bytes = 0
        var outer: (char: Character, length: Int)?
        while cursor < text.length {
            let lineStart = cursor
            let (current, next) = line(at: cursor)
            if let fence = outer {
                if isClosingFence(current, char: fence.char, minLength: fence.length) { outer = nil }
                cursor = next
                continue
            }
            let currentNS = current as NSString
            guard let open = fenceOpen.firstMatch(in: current, range: NSRange(location: 0, length: currentNS.length)) else {
                cursor = next
                continue
            }
            let fence = currentNS.substring(with: open.range(at: 1))
            guard let fenceChar = fence.first else { cursor = next; continue }
            // JavaScript trim and `\s`, as RN (liveVisualBlocks.ts:166-174).
            let info = GenUiValidator.jsTrimmed(currentNS.substring(with: open.range(at: 2)))
            // By scalar: a backtick followed by a combining mark is one Character, but RN still sees the backtick.
            if fenceChar == "`", info.unicodeScalars.contains("`") { cursor = next; continue }
            let scalars = info.unicodeScalars
            let firstSpace = scalars.firstIndex(where: GenUiValidator.isJavaScriptWhitespace)
            let language = GenUiValidator.asciiLowercased(String(firstSpace.map { scalars[..<$0] } ?? scalars[...]))
            guard language == "genui" || language == "interactive-card" else {
                outer = (fenceChar, fence.count)
                cursor = next
                continue
            }
            let meta = firstSpace.map { String(scalars[scalars.index(after: $0)...]) } ?? ""
            let bodyStart = next
            var bodyEnd = text.length, scan = bodyStart, closed = false
            while scan < text.length {
                let (scanLine, scanNext) = line(at: scan)
                if isClosingFence(scanLine, char: fenceChar, minLength: fence.count) {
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
