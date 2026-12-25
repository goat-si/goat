import Foundation

/// Finds List and Form rows that hold several buttons of which one has no button style. A tap anywhere in such a row runs
/// every button without a style, so touching a text can delete something.
struct ListRowButtonScan {
    struct Finding: Hashable { let file: String, lines: [Int] }

    private struct Token { let text: String, line: Int }
    private struct Source { let name: String, tokens: [Token], partner: [Int] }
    private struct Span: Hashable { let file: Int, low: Int, high: Int }

    private static let buttons: Set<String> = ["Button", "Link", "ShareLink", "NavigationLink"]
    private static let stacks: Set<String> = ["HStack", "VStack", "ZStack", "ViewThatFits", "Grid", "LabeledContent"]
    /// Buttons in these are not in the row, or not in a List.
    private static let elsewhere: Set<String> = [
        "Menu", "contextMenu", "swipeActions", "toolbar", "ToolbarItem", "alert", "confirmationDialog", "sheet", "popover",
        "fullScreenCover", "navigationDestination", "safeAreaInset", "overlay", "background", "ScrollView", "LazyVStack", "List", "Form",
    ]

    static func findings(in files: [(name: String, text: String)]) -> Set<Finding> {
        let sources = files.map { source($0.name, $0.text) }
        var types: [String: [Span]] = [:], members: [String: [Span]] = [:]
        var open: [Span] = []
        for (file, source) in sources.enumerated() {
            let tokens = source.tokens
            for i in tokens.indices {
                switch tokens[i].text {
                case "struct" where i + 1 < tokens.count:
                    guard let brace = tokens[i...].firstIndex(where: { $0.text == "{" }),
                          tokens[i..<brace].contains(where: { $0.text == "View" }) else { continue }
                    types[tokens[i + 1].text, default: []].append(Span(file: file, low: brace, high: source.partner[brace]))
                case "some" where i + 2 < tokens.count && tokens[i + 1].text == "View" && tokens[i + 2].text == "{":
                    guard let name = memberName(before: i, in: source) else { continue }
                    members[key(source.name, name), default: []].append(Span(file: file, low: i + 2, high: source.partner[i + 2]))
                case "List", "Form":
                    let end = callEnd(i, source)
                    if end > i + 1 { open.append(Span(file: file, low: i + 1, high: end)) }
                default: break
                }
            }
        }
        // Every view a List shows, through the views it is made of.
        var seen: Set<Span> = []
        while let span = open.popLast() {
            guard seen.insert(span).inserted else { continue }
            let source = sources[span.file]
            for token in source.tokens[span.low..<min(span.high, source.tokens.count)] {
                open += types[token.text] ?? []
                open += members[key(source.name, token.text)] ?? []
            }
        }
        var found: Set<Finding> = []
        for span in seen {
            let source = sources[span.file]
            var row: [(line: Int, styled: Bool)] = []
            walk(span.low, span.high, source, styled: false, inStack: false, row: &row) { row in
                guard row.count > 1, row.contains(where: { !$0.styled }) else { return }
                found.insert(Finding(file: source.name, lines: row.map(\.line)))
            }
        }
        return found
    }

    private static func walk(
        _ low: Int, _ high: Int, _ source: Source, styled: Bool, inStack: Bool,
        row: inout [(line: Int, styled: Bool)], report: ([(line: Int, styled: Bool)]) -> Void
    ) {
        var i = low
        while i < min(high, source.tokens.count) {
            let text = source.tokens[i].text
            let end = callEnd(i, source)
            guard end > i + 1 else { i += 1; continue }
            if elsewhere.contains(text) { i = end; continue }
            let isStyled = styled || modifiers(from: end, source).contains("buttonStyle")
            if buttons.contains(text) {
                row.append((source.tokens[i].line, isStyled))
            } else if stacks.contains(text), !inStack {
                var inner: [(line: Int, styled: Bool)] = []
                walk(i + 1, end, source, styled: isStyled, inStack: true, row: &inner, report: report)
                report(inner)
            } else {
                walk(i + 1, end, source, styled: isStyled, inStack: inStack, row: &row, report: report)
            }
            i = end
        }
    }

    private static func key(_ file: String, _ member: String) -> String {
        (file.split(separator: "/").last ?? "").prefix { $0 != "+" && $0 != "." } + "." + member
    }

    private static func isName(_ text: String) -> Bool { text.first.map { $0.isLetter || $0 == "_" } ?? false }

    private static func memberName(before some: Int, in source: Source) -> String? {
        let start = max(0, some - 80)
        guard let word = source.tokens[start..<some].lastIndex(where: { $0.text == "func" || $0.text == "var" }) else { return nil }
        return source.tokens[word + 1].text
    }

    /// The token after a call with its arguments and trailing closures, or the next token when this is no call.
    private static func callEnd(_ i: Int, _ source: Source) -> Int {
        let tokens = source.tokens
        guard isName(tokens[i].text) else { return i + 1 }
        var j = i + 1
        if j < tokens.count, tokens[j].text == "(" { j = source.partner[j] + 1 }
        while j < tokens.count, tokens[j].text == "{" {
            j = source.partner[j] + 1
            guard j + 2 < tokens.count, isName(tokens[j].text), tokens[j + 1].text == ":", tokens[j + 2].text == "{" else { break }
            j += 2
        }
        return j
    }

    private static func modifiers(from start: Int, _ source: Source) -> [String] {
        var names: [String] = [], j = start
        while j + 1 < source.tokens.count, source.tokens[j].text == ".", isName(source.tokens[j + 1].text) {
            names.append(source.tokens[j + 1].text)
            j = callEnd(j + 1, source)
        }
        return names
    }

    /// Names and brackets. Comments, strings and #if lines are left out.
    private static func source(_ name: String, _ text: String) -> Source {
        let bytes = Array(text.utf8)
        var tokens: [Token] = [], partner: [Int] = [], open: [Int] = [], line = 1, i = 0
        func at(_ k: Int) -> UInt8 { k < bytes.count ? bytes[k] : 0 }
        func isWord(_ b: UInt8) -> Bool { b == 95 || (48...57).contains(b) || (65...90).contains(b) || (97...122).contains(b) }
        func skipString(_ start: Int) -> Int {
            let isLong = at(start + 1) == 34 && at(start + 2) == 34
            var k = start + (isLong ? 3 : 1), depth = 0
            while k < bytes.count {
                if bytes[k] == 10 { line += 1; if !isLong, depth == 0 { return k + 1 } }
                if bytes[k] == 92, at(k + 1) == 40 { depth += 1; k += 2; continue }
                if depth > 0 {
                    if bytes[k] == 34 { k = skipString(k); continue }
                    if bytes[k] == 40 { depth += 1 } else if bytes[k] == 41 { depth -= 1 }
                } else if bytes[k] == 92 {
                    k += 1
                } else if bytes[k] == 34, !isLong || (at(k + 1) == 34 && at(k + 2) == 34) {
                    return k + (isLong ? 3 : 1)
                }
                k += 1
            }
            return k
        }
        while i < bytes.count {
            let b = bytes[i]
            if b == 10 { line += 1; i += 1 } else if b == 47, at(i + 1) == 47 {
                while i < bytes.count, bytes[i] != 10 { i += 1 }
            } else if b == 47, at(i + 1) == 42 {
                while i < bytes.count, !(bytes[i] == 42 && at(i + 1) == 47) { if bytes[i] == 10 { line += 1 }; i += 1 }
                i += 2
            } else if b == 35, at(i + 1) == 105 || at(i + 1) == 101 {
                while i < bytes.count, bytes[i] != 10 { i += 1 }
            } else if b == 34 {
                i = skipString(i)
            } else if isWord(b) {
                var k = i
                while k < bytes.count, isWord(bytes[k]) { k += 1 }
                tokens.append(Token(text: String(decoding: bytes[i..<k], as: UTF8.self), line: line))
                partner.append(tokens.count - 1)
                i = k
            } else {
                if "(){}[].:".utf8.contains(b) {
                    tokens.append(Token(text: String(UnicodeScalar(b)), line: line))
                    partner.append(tokens.count - 1)
                    if "({[".utf8.contains(b) { open.append(tokens.count - 1) } else if ")}]".utf8.contains(b), let start = open.popLast() {
                        partner[start] = tokens.count - 1
                    }
                }
                i += 1
            }
        }
        return Source(name: name, tokens: tokens, partner: partner)
    }
}
