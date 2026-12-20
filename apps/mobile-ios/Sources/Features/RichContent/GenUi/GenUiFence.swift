import Foundation

/// GenUI cards (and UTF-8 source bytes) a message may still render; the rest stay code blocks.
struct GenUiBudget: Equatable {
    var cards: Int
    var bytes: Int
    static let maxCardsPerMessage = 8
    static let maxSourceBytesPerMessage = 262_144
    static let message = GenUiBudget(cards: maxCardsPerMessage, bytes: maxSourceBytesPerMessage)
    static let none = GenUiBudget(cards: 0, bytes: 0)
}

/// A piece of assistant markdown: text, or a GenUI card fence. Offsets are UTF-16.
enum GenUiFenceSegment: Equatable {
    case markdown(String, sourceOffset: Int)
    case genui(code: String, language: String, title: String?, closed: Bool, isFinal: Bool, sourceOffset: Int)
}

/// GenUI fence splitter & title parser routed through Rust `wire_rich_ffi.rs` (`canImport(GoatClientCore)`).
enum GenUiFence {
    private static let backtick: UInt16 = 0x60, tilde: UInt16 = 0x7E, space: UInt16 = 0x20, tab: UInt16 = 0x09
    private static let carriageReturn: UInt16 = 0x0D, lineFeed: UInt16 = 0x0A

    struct OpeningFence: Equatable { let char: UInt16; let length: Int; let info: String }
    struct ScanCounter { var steps = 0 }

    static func openingFence(_ line: String, counter: inout ScanCounter) -> OpeningFence? {
        let units = Array(line.utf16); var index = 0
        while index < units.count, index < 3, units[index] == space { index += 1; counter.steps += 1 }
        guard index < units.count, units[index] == backtick || units[index] == tilde else { return nil }
        let char = units[index], start = index
        while index < units.count, units[index] == char { index += 1; counter.steps += 1 }
        guard index - start >= 3 else { return nil }
        for unit in units[index...] { counter.steps += 1; if unit == carriageReturn || unit == lineFeed { return nil } }
        return OpeningFence(char: char, length: index - start, info: String(decoding: units[index...], as: UTF16.self))
    }

    static func isClosingFence(_ line: String, char: UInt16, minLength: Int, counter: inout ScanCounter) -> Bool {
        let units = Array(line.utf16); var index = 0
        while index < units.count, index < 3, units[index] == space { index += 1; counter.steps += 1 }
        let start = index
        while index < units.count, units[index] == char { index += 1; counter.steps += 1 }
        guard index - start >= minLength else { return false }
        for unit in units[index...] { counter.steps += 1; if unit != space && unit != tab { return false } }
        return true
    }

    static func title(fromMeta meta: String) -> String? {
        #if canImport(GoatClientCore)
        return RustRichContentBridge.routeFence(info: "genui \(meta)", isClosed: true, mathEnabled: false, genuiBudgeted: true)?.meta.title
        #else
        let scalars = Array(GenUiValidator.jsTrimmed(meta).unicodeScalars), key = Array("title=".unicodeScalars)
        for index in 0..<scalars.count where index + key.count <= scalars.count {
            guard index == 0 || GenUiValidator.isJavaScriptWhitespace(scalars[index - 1]) else { continue }
            guard zip(scalars[index..<(index + key.count)], key).allSatisfy({
                $0.0 == $0.1 || ($0.0.isASCII && Character($0.0).lowercased() == String($0.1))
            }) else { continue }
            let valueStart = index + key.count
            guard valueStart < scalars.count, !GenUiValidator.isJavaScriptWhitespace(scalars[valueStart]) else { continue }
            let quote = scalars[valueStart]
            let slice: ArraySlice<Unicode.Scalar> = if (quote == "\"" || quote == "'"),
               let close = scalars[(valueStart + 1)...].firstIndex(of: quote) {
                scalars[(valueStart + 1)..<close]
            } else {
                scalars[valueStart..<(scalars[valueStart...].firstIndex(where: GenUiValidator.isJavaScriptWhitespace) ?? scalars.count)]
            }
            let title = GenUiValidator.jsTrimmed(String(String.UnicodeScalarView(slice)))
            return title.isEmpty ? nil : title
        }
        return nil
        #endif
    }

    private static func mentionsCard(_ markdown: String) -> Bool {
        let lower = GenUiValidator.asciiLowercasedBytes(markdown)
        return GenUiValidator.bytes(lower, contain: "genui") || GenUiValidator.bytes(lower, contain: "interactive-card")
    }

    static func split(_ markdown: String, streaming: Bool = false, budget: GenUiBudget = .message) -> [GenUiFenceSegment] {
        var counter = ScanCounter()
        return split(markdown, streaming: streaming, budget: budget, counter: &counter)
    }

    static func split(_ markdown: String, streaming: Bool = false, budget: GenUiBudget = .message,
                      counter: inout ScanCounter) -> [GenUiFenceSegment] {
        #if canImport(GoatClientCore)
        counter.steps += markdown.utf16.count
        guard mentionsCard(markdown) else { return [.markdown(markdown, sourceOffset: 0)] }
        return RustRichContentBridge.splitGenUiSegments(from: markdown, streaming: streaming, budget: budget)
            ?? [.markdown(markdown, sourceOffset: 0)]
        #else
        let text = markdown as NSString
        counter.steps += text.length
        guard mentionsCard(markdown) else { return [.markdown(markdown, sourceOffset: 0)] }
        func line(at start: Int) -> (line: String, next: Int) {
            let newline = text.range(of: "\n", range: NSRange(location: start, length: text.length - start)).location
            let end = newline == NSNotFound ? text.length : newline
            counter.steps += end - start + 1
            let length = end > start && text.character(at: end - 1) == carriageReturn ? end - start - 1 : end - start
            return (text.substring(with: NSRange(location: start, length: length)), newline == NSNotFound ? text.length : newline + 1)
        }
        var segments: [GenUiFenceSegment] = [], cursor = 0, markdownStart = 0, cards = 0, bytes = 0
        var outer: (char: UInt16, length: Int)?
        while cursor < text.length {
            let lineStart = cursor
            let (current, next) = line(at: cursor)
            if let fence = outer {
                if isClosingFence(current, char: fence.char, minLength: fence.length, counter: &counter) { outer = nil }
                cursor = next; continue
            }
            guard let open = openingFence(current, counter: &counter) else { cursor = next; continue }
            let info = GenUiValidator.jsTrimmed(open.info)
            if open.char == backtick, info.unicodeScalars.contains("`") { cursor = next; continue }
            let scalars = info.unicodeScalars
            let firstSpace = scalars.firstIndex(where: GenUiValidator.isJavaScriptWhitespace)
            let language = GenUiValidator.asciiLowercased(String(firstSpace.map { scalars[..<$0] } ?? scalars[...]))
            guard language == "genui" || language == "interactive-card" else { outer = (open.char, open.length); cursor = next; continue }
            let meta = firstSpace.map { String(scalars[scalars.index(after: $0)...]) } ?? ""
            let bodyStart = next
            var bodyEnd = text.length, scan = bodyStart, closed = false
            while scan < text.length {
                let (scanLine, scanNext) = line(at: scan)
                if isClosingFence(scanLine, char: open.char, minLength: open.length, counter: &counter) {
                    bodyEnd = scan; closed = true; scan = scanNext; break
                }
                scan = scanNext
            }
            if lineStart > markdownStart {
                segments.append(.markdown(text.substring(with: NSRange(location: markdownStart, length: lineStart - markdownStart)), sourceOffset: markdownStart))
            }
            var bodyLength = bodyEnd - bodyStart
            if bodyLength > 0, text.character(at: bodyStart + bodyLength - 1) == 0x0A {
                bodyLength -= 1
                if bodyLength > 0, text.character(at: bodyStart + bodyLength - 1) == 0x0D { bodyLength -= 1 }
            }
            let body = text.substring(with: NSRange(location: bodyStart, length: bodyLength)), size = body.utf8.count
            if cards >= budget.cards || bytes + size > budget.bytes {
                segments.append(.markdown(text.substring(with: NSRange(location: lineStart, length: scan - lineStart)), sourceOffset: lineStart))
            } else {
                cards += 1; bytes += size
                segments.append(.genui(code: body, language: language, title: title(fromMeta: meta), closed: closed, isFinal: closed || !streaming, sourceOffset: lineStart))
            }
            markdownStart = scan; cursor = scan
        }
        if segments.isEmpty { return [.markdown(markdown, sourceOffset: 0)] }
        if markdownStart < text.length { segments.append(.markdown(text.substring(from: markdownStart), sourceOffset: markdownStart)) }
        return segments
        #endif
    }

    static func budgetAfter(_ markdown: String, _ budget: GenUiBudget, streaming: Bool = false) -> GenUiBudget {
        var left = budget
        for case .genui(let code, _, _, _, _, _) in split(markdown, streaming: streaming, budget: budget) {
            left.cards -= 1; left.bytes -= code.utf8.count
        }
        return left
    }

    static func fencedCodeBlock(language: String, code: String) -> String {
        var longest = 0, run = 0
        for scalar in code.unicodeScalars { run = scalar == "`" ? run + 1 : 0; longest = max(longest, run) }
        let fence = String(repeating: "`", count: max(3, longest + 1))
        let info = String(String.UnicodeScalarView(language.unicodeScalars.filter { $0 != "`" && $0 != "\r" && $0 != "\n" }))
        return "\(fence)\(info)\n\(code)\n\(fence)"
    }
}
