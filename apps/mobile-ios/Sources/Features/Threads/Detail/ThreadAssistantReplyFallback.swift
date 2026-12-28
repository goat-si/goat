#if !canImport(GoatClientCore)
import Foundation

/// Pure Swift copy of Rust `sanitize_assistant_reply` for builds without the Rust core. Ports
/// `crates/goat2-client-core/src/internal_delivery/`: `assistant_reply.rs`, the leaked echo rules of `turn_echo.rs`
/// and the reply rules of `assistant_sanitize.rs`. Offsets count Unicode scalars, so CRLF never joins into one.
enum ThreadAssistantReplyFallback {
    private typealias Scalars = ArraySlice<Unicode.Scalar>
    private typealias Fence = (mark: Unicode.Scalar, length: Int)

    static func sanitize(_ raw: String, streaming: Bool) -> String {
        let text = ThreadLeafDirectives.strip(raw, streaming: streaming)
        let whole = Scalars(Array(text.unicodeScalars))
        let start = echoAnswerStart(whole)
        let answer = start == whole.startIndex ? whole : whole[start...].trimmedStart
        guard answer.contains("<") else { return answer.string }
        let stripped = stripProtocolBlocks(answer, afterEcho: start > whole.startIndex, streaming: streaming)
        return stripped.changed ? stripped.text : answer.string
    }

    // MARK: - Leaked turn echo after a silent marker (`turn_echo.rs`)

    private static let firstUnitMaxUTF16 = 256
    private static let holdMaxBytes = 64
    private static let echoRoles = ["user", "assistant", "system", "model", "human", "developer"]
    private static let echoTags = [
        "user_request", "additional_metadata", "user_query", "user_input", "user_message", "user_instructions",
        "system-reminder", "system_reminder", "environment_context", "remote_reports", "conversation_summary",
        "user_prompt",
    ]
    private static let wakePrefixes = ["[GOAT ", "[GOAT:"]
    private static let workerRecapPrefix = "Silent worker recap ("

    private enum Envelope {
        case open(String), openWithText(String), whole, close
    }

    /// Where the answer starts in a reply that opens with a silent marker and a leaked echo; the start otherwise.
    private static func echoAnswerStart(_ text: Scalars) -> Int {
        guard let (first, rest) = firstUnitAndRest(text), isWholePlaceholder(withoutMarks(first)),
              let at = answerAfterEcho(rest, streaming: true) else { return text.startIndex }
        return at
    }

    /// `:mark[NO_REPLY]{rank=1}` reads as its text (`strip_inline_marks`).
    private static func withoutMarks(_ text: Scalars) -> Scalars {
        let bytes = Array(text.string.utf8)
        guard let pieces = InlineMarkScanner.pieces(bytes) else { return text }
        return Scalars(Array(String(decoding: pieces.flatMap { bytes[$0.range] }, as: UTF8.self).unicodeScalars))
    }

    /// The opening placeholder candidate (first line, or a whole fenced block) and what follows it.
    private static func firstUnitAndRest(_ text: Scalars) -> (Scalars, Scalars)? {
        let body = text.trimmedStart
        var headEnd = body.startIndex, units = 0
        while headEnd < body.endIndex {
            units += UTF16.width(body[headEnd])
            if units > firstUnitMaxUTF16 + 1 { break }
            headEnd += 1
        }
        let head = body[body.startIndex..<headEnd]
        let unitEnd: Int
        if let fence = fence(of: head) {
            guard let firstBreak = head.firstIndex(of: "\n") else { return nil }
            var position = firstBreak + 1
            while true {
                guard let lineEnd = head[position...].firstIndex(of: "\n") else { return nil }
                let line = head[position..<lineEnd].trimmed
                let close = line.prefix { $0 == fence.mark }.count
                if close >= fence.length, close == line.count { unitEnd = lineEnd; break }
                position = lineEnd + 1
            }
        } else {
            guard let lineEnd = head.firstIndex(of: "\n") else { return nil }
            unitEnd = lineEnd
        }
        let first = body[body.startIndex..<unitEnd]
        guard first.reduce(0, { $0 + UTF16.width($1) }) <= firstUnitMaxUTF16 else { return nil }
        return (first.trimmed, body[(unitEnd + 1)...])
    }

    private static func fence(of line: Scalars) -> Fence? {
        guard let mark = line.first, mark == "`" || mark == "~" else { return nil }
        let length = line.prefix { $0 == mark }.count
        return length >= 3 ? (mark, length) : nil
    }

    static func isWholePlaceholder(_ text: String, bot: Bool) -> Bool {
        isWholePlaceholder(Scalars(Array(text.unicodeScalars)), bot: bot)
    }

    /// `feed_rules.rs` `is_whole_placeholder`, which decides for a single first unit.
    private static func isWholePlaceholder(_ text: Scalars, bot: Bool = false) -> Bool {
        let inner = unwrapWholeCodeMarker(text.trimmed).trimmed
        guard !inner.isEmpty else { return false }
        let exact = ["nothing_to_do", "[NOTHING_TO_DO]", "NO_REPORT", "NO_REPLY"] + (bot ? ["HEARTBEAT_OK"] : [])
        if exact.contains(where: inner.equalsIgnoringCase) { return true }
        if let rest = inner.dropping("[SILENT]"), rest.first.map({ $0.properties.isWhitespace }) ?? true { return true }
        if inner.count <= 128 {
            let quoted: (Unicode.Scalar) -> Bool = { $0.properties.isWhitespace || "\"'*~_>`“”‘’".unicodeScalars.contains($0) }
            let closing: (Unicode.Scalar) -> Bool = { $0.properties.isWhitespace || ".!。…".unicodeScalars.contains($0) }
            let unquoted = inner.drop(while: quoted).trimmingEnd(quoted).trimmingEnd(closing).drop(while: quoted).trimmingEnd(quoted)
            if unquoted.count != inner.count, unquoted.string == "[SILENT]" || exact.contains(where: unquoted.equalsIgnoringCase) {
                return true
            }
        }
        let wrapping: (Unicode.Scalar) -> Bool = {
            $0.properties.isWhitespace || "()[]<>*`~_\"'.!…-—–。".unicodeScalars.contains($0)
        }
        let bare = inner.drop(while: wrapping).trimmingEnd(wrapping)
        if bot, bare.equalsIgnoringCase("HEARTBEAT_OK") { return true }
        if bot, inner.contains(where: { "`~*".unicodeScalars.contains($0) }), exact.contains(where: bare.equalsIgnoringCase) { return true }
        let core = bare.string
            .replacingOccurrences(of: "_", with: " ").replacingOccurrences(of: "-", with: " ")
            .lowercased().split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return [
            "no response", "no reply", "no final message", "no further response", "no response needed",
            "no reply needed", "응답 없음", "답변 없음",
        ].contains(core)
    }

    private static func unwrapWholeCodeMarker(_ text: Scalars) -> Scalars {
        if text.count >= 6, text.hasPrefix("```") || text.hasPrefix("~~~"), let mark = text.first {
            let open = text.prefix { $0 == mark }.count
            guard let newline = text[(text.startIndex + open)...].firstIndex(of: "\n") else { return text }
            let info = text[(text.startIndex + open)..<newline].trimmed
            if info.contains(where: { $0.properties.isWhitespace || $0 == "`" }) { return text }
            var position = newline + 1
            while position < text.endIndex {
                let lineEnd = text[position...].firstIndex(of: "\n") ?? text.endIndex
                let line = text[position..<lineEnd].trimmed
                let close = line.prefix { $0 == mark }.count
                if close >= open, close == line.count {
                    let trailing = lineEnd < text.endIndex ? text[(lineEnd + 1)...].trimmed : []
                    return trailing.isEmpty ? text[(newline + 1)..<position].trimmed : text
                }
                position = lineEnd + 1
            }
            return text
        }
        if text.count >= 2, text.first == "`", text.last == "`", !text.hasPrefix("``") {
            let inner = text.dropFirst().dropLast()
            if !inner.contains("`"), !inner.contains("\n") { return inner.trimmed }
        }
        return text
    }

    /// The index after `</name ... >`, matching the name without case.
    private static func closeTagEnd(in text: Scalars, name: String) -> Int? {
        var from = text.startIndex
        while let found = text[from...].find("</") {
            let start = found + 2
            if text[start...].hasPrefixIgnoringCase(name) {
                let after = text[(start + name.unicodeScalars.count)...].trimmedStart
                if after.first == ">" { return after.startIndex + 1 }
            }
            from = start
        }
        return nil
    }

    private static func templateTagName(_ rest: Scalars) -> String? {
        guard let end = rest.firstIndex(where: { $0 == ">" || $0.properties.isWhitespace }) else { return nil }
        let name = rest[rest.startIndex..<end]
        return echoTags.contains(where: name.equalsIgnoringCase) ? name.string : nil
    }

    private static func envelopeLine(_ raw: Scalars) -> Envelope? {
        let line = raw.trimmed
        if let rest = line.dropping("</") {
            guard let name = templateTagName(rest) else { return nil }
            let after = rest.dropFirst(name.unicodeScalars.count).trimmedStart
            guard after.first == ">" else { return nil }
            return after.dropFirst().trimmed.isEmpty ? .close : nil
        }
        guard let rest = line.dropping("<"), let name = templateTagName(rest),
              let bracket = rest.firstIndex(of: ">") else { return nil }
        let after = rest[(bracket + 1)...]
        if after.trimmed.isEmpty { return .open(name) }
        if let end = closeTagEnd(in: after, name: name) { return after[end...].trimmed.isEmpty ? .whole : nil }
        if after.first?.properties.isWhitespace == true, !startsWithWake(after.trimmedStart) { return nil }
        return .openWithText(name)
    }

    /// Where text follows a whole `<tag>…</tag>` on the same line.
    private static func wholeEnvelopeTail(_ raw: Scalars) -> Int? {
        guard let rest = raw.trimmedStart.dropping("<"), let name = templateTagName(rest),
              let bracket = rest.firstIndex(of: ">"),
              let tailAt = closeTagEnd(in: raw[(bracket + 1)...], name: name) else { return nil }
        let tail = raw[tailAt...].trimmedStart
        return tail.trimmed.isEmpty ? nil : tail.startIndex
    }

    private static func startsWithWake(_ text: Scalars) -> Bool {
        wakePrefixes.contains(where: text.hasPrefix)
    }

    private static func mayBecomeWake(_ text: Scalars) -> Bool {
        let part = text.string
        return wakePrefixes.contains { $0.unicodeScalars.starts(with: part.unicodeScalars) }
    }

    private static func mayStartEchoLine(_ partial: Scalars, afterRole: Bool) -> Bool {
        guard partial.string.utf8.count <= holdMaxBytes else { return false }
        let line = partial.trimmed
        if line.isEmpty { return true }
        let role = (line.last == ":" ? line.dropLast() : line).trimmingEnd { $0.properties.isWhitespace }
        if !afterRole, echoRoles.contains(where: { Scalars(Array($0.unicodeScalars)).hasPrefixIgnoringCase(role.string) }) {
            return true
        }
        if mayBecomeWake(line) || workerRecapPrefix.unicodeScalars.starts(with: line) { return true }
        guard let rest = line.dropping("<") else { return false }
        let name = rest.dropping("/") ?? rest
        if echoTags.contains(where: { Scalars(Array($0.unicodeScalars)).hasPrefixIgnoringCase(name.string) }) { return true }
        guard let tag = templateTagName(rest), let after = rest.dropFirst(tag.unicodeScalars.count).dropping(">") else { return false }
        return mayBecomeWake(after.trimmedStart)
    }

    /// Reads what follows a marker line and returns where an answer starts after internal text, if one does.
    private static func answerAfterEcho(_ rest: Scalars, streaming: Bool) -> Int? {
        var openBlock: String?
        var blockFence: Fence?
        var afterRole = false, isInternal = false
        var offset = rest.startIndex, lineEnd = rest.startIndex
        var carried: Int?
        while true {
            let rawAt: Int
            if let at = carried {
                rawAt = at
                carried = nil
            } else {
                guard offset < rest.endIndex else { break }
                rawAt = offset
                offset = rest[offset...].firstIndex(of: "\n").map { $0 + 1 } ?? rest.endIndex
                lineEnd = offset
            }
            let raw = rest[rawAt..<lineEnd]
            let answer = isInternal ? rawAt : nil
            if let name = openBlock {
                let found = fence(of: raw.trimmedStart)
                let inCode = blockFence != nil
                if let held = blockFence {
                    if let found, found.mark == held.mark, found.length >= held.length { blockFence = nil }
                } else {
                    blockFence = found
                }
                if let end = closeTagEnd(in: raw, name: name),
                   !inCode || raw.trimmedStart.hasPrefix("</") || raw[end...].trimmed.isEmpty {
                    openBlock = nil
                    blockFence = nil
                    let tail = raw[end...].trimmedStart
                    if !tail.isEmpty { carried = tail.startIndex }
                }
                continue
            }
            let complete = raw.last == "\n"
            let line = raw.trimmed
            if line.isEmpty {
                if complete { continue }
                break
            }
            if let at = wholeEnvelopeTail(raw) {
                carried = at
                isInternal = true
                afterRole = false
                continue
            }
            let envelope = envelopeLine(line)
            if case .openWithText(let name) = envelope, !streaming, closeTagEnd(in: rest[offset...], name: name) == nil {
                return answer
            }
            switch envelope {
            case .open(let name), .openWithText(let name):
                openBlock = name
            case .whole, .close:
                break
            case nil:
                // A sender note or a recap has a body of its own; without an envelope nothing marks its end.
                if line.hasPrefix("[GOAT:") || line.hasPrefix(workerRecapPrefix) { return nil }
                if startsWithWake(line) { break }
                if !complete {
                    if streaming, mayStartEchoLine(raw, afterRole: afterRole) { return nil }
                    return answer
                }
                let role = (line.last == ":" ? line.dropLast() : line).trimmingEnd { $0.properties.isWhitespace }
                if echoRoles.contains(where: role.equalsIgnoringCase) {
                    afterRole = true
                    continue
                }
                return answer
            }
            isInternal = true
            afterRole = false
        }
        return nil
    }

    // MARK: - Leaked protocol blocks (`assistant_sanitize.rs`, reply rules)

    private static let protocolTags = ["user_request", "additional_metadata", "remote_reports"]

    private static func fenceOpener(_ line: Scalars) -> (fence: Fence, tail: Scalars)? {
        var index = line.startIndex
        while index < line.endIndex, index - line.startIndex < 3, line[index] == " " || line[index] == "\t" { index += 1 }
        guard let found = fence(of: line[index...]) else { return nil }
        return (found, line[(index + found.length)...])
    }

    private static func isClosingFence(_ line: Scalars, _ open: Fence) -> Bool {
        guard let found = fenceOpener(line) else { return false }
        return found.fence.mark == open.mark && found.fence.length >= open.length && found.tail.trimmed.isEmpty
    }

    private static func openTag(_ line: Scalars) -> (tag: String, after: Int)? {
        let trimmed = line.drop { $0 == " " || $0 == "\t" }
        for tag in protocolTags where trimmed.hasPrefixIgnoringCase("<\(tag)>") {
            return (tag, trimmed.startIndex + tag.unicodeScalars.count + 2)
        }
        return nil
    }

    private static func afterLeadingCloseTag(_ line: Scalars, _ tag: String) -> Scalars? {
        let trimmed = line.drop { $0 == " " || $0 == "\t" }
        guard trimmed.hasPrefixIgnoringCase("</\(tag)>") else { return nil }
        return trimmed.dropFirst(tag.unicodeScalars.count + 3).drop { $0 == " " || $0 == "\t" }
    }

    private static func endsWithCloseTag(_ line: Scalars, _ tag: String) -> Bool {
        let trimmed = line.trimmingEnd { $0.properties.isWhitespace }
        let count = tag.unicodeScalars.count + 3
        return trimmed.count >= count && trimmed.suffix(count).equalsIgnoringCase("</\(tag)>")
    }

    private static func closesBlock(_ line: Scalars, _ tag: String) -> Bool {
        afterLeadingCloseTag(line, tag) != nil || endsWithCloseTag(line, tag)
    }

    private static func isProtocolTagLine(_ line: Scalars) -> Bool {
        openTag(line) != nil || protocolTags.contains { closesBlock(line, $0) }
    }

    /// What earlier look-aheads learned, so that many fences stay linear.
    private struct CodeLookahead {
        var neverCloses: [Unicode.Scalar: Int] = [:]
        var nextTagLine = 0

        /// Whether a closing `tag` line inside this fence is quoted code: the fence closes and the block's own
        /// closing line still follows it.
        mutating func quotesClosingTag(_ lines: [Scalars], from start: Int, fence: Fence, tag: String) -> Bool {
            if fence.length >= neverCloses[fence.mark, default: .max] { return false }
            guard let end = (start..<lines.count).first(where: { isClosingFence(lines[$0], fence) }) else {
                neverCloses[fence.mark] = fence.length
                return false
            }
            if nextTagLine <= end {
                nextTagLine = ((end + 1)..<lines.count).first { isProtocolTagLine(lines[$0]) } ?? lines.count
            }
            return nextTagLine < lines.count && closesBlock(lines[nextTagLine], tag)
        }
    }

    private static func isRoleHeader(_ line: Scalars) -> Bool {
        let trimmed = line.trimmed
        return ["user", "assistant", "model", "system"].contains(where: trimmed.equalsIgnoringCase)
    }

    private static func isMarkerFirstLine(_ line: Scalars) -> Bool {
        let before: (Unicode.Scalar) -> Bool = {
            $0.properties.isWhitespace || "`\"'()*[]<>_.-—–".unicodeScalars.contains($0)
        }
        if let after = line.drop(while: before).dropping("NO_REPLY"),
           after.allSatisfy({ before($0) || "!…。".unicodeScalars.contains($0) }) { return true }
        let lead = line.drop { $0.properties.isWhitespace || "`\"'()*".unicodeScalars.contains($0) }
        guard let after = lead.dropping("[SILENT]") else { return false }
        return after.first.map { $0.properties.isWhitespace } ?? true
    }

    private static func hasClosingTagAhead(_ lines: [Scalars], from start: Int, tag: String) -> Bool {
        var inner: Fence?
        for line in lines[start...] {
            if let open = inner {
                if isClosingFence(line, open) { inner = nil }
            } else if let found = fenceOpener(line) {
                inner = found.fence
            } else if afterLeadingCloseTag(line, tag) != nil {
                return true
            }
        }
        return false
    }

    private static func isPartialOpenTag(_ line: Scalars) -> Bool {
        !line.isEmpty && protocolTags.contains { tag in
            let open = Scalars(Array("<\(tag)>".unicodeScalars))
            return open.count > line.count && open.hasPrefixIgnoringCase(line.string)
        }
    }

    /// Cuts what is left of a next envelope after the last stripped block (`<ADDIT`, `us`, `user` then `<USER_RE`),
    /// and for a streaming reply a first envelope that has only started.
    private static func cutPartialTail(_ out: inout [Scalars], afterBlock: Int?, streaming: Bool) -> Bool {
        var filled: [Int] = []
        for index in out.indices.reversed() where !out[index].trimmed.isEmpty {
            filled.append(index)
            if filled.count == 3 { break }
        }
        guard let last = filled.first else { return false }
        let line = out[last].trimmed
        let partialTag = isPartialOpenTag(line)
        let before = filled.count > 1 ? filled[1] : nil
        let roleBefore = before.flatMap { out[$0].trimmed.string == "user" ? $0 : nil }
        var cut: Int?
        if let at = afterBlock {
            if last >= at, before.map({ $0 < at }) ?? true {
                let word = line.string
                let partialRole = word == "user" || (streaming && "user".unicodeScalars.starts(with: word.unicodeScalars))
                cut = partialTag || partialRole ? last : nil
            } else if partialTag, filled.count < 3 || filled[2] < at {
                cut = roleBefore
            }
        }
        if cut == nil, streaming, partialTag, line.count > 1 { cut = roleBefore ?? last }
        guard let cut else { return false }
        out.removeSubrange(cut...)
        return true
    }

    private static func stripProtocolBlocks(_ text: Scalars, afterEcho: Bool, streaming: Bool) -> (text: String, changed: Bool) {
        let normalized = text.string.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        let lines = Array(normalized.unicodeScalars).split(separator: "\n", omittingEmptySubsequences: false)
        var out: [Scalars] = []
        var fence: Fence?, innerFence: Fence?
        var activeTag: String?
        var strippedAny = false, changed = false, codeQuotesTag = false
        var afterBlock: Int? = afterEcho ? 0 : nil
        var lookahead = CodeLookahead()
        // A scan that found no closing line also answers for every later line, so many unclosed tags stay linear.
        var neverCloses: Set<String> = []

        for (index, rawLine) in lines.enumerated() {
            var line = rawLine
            if let tag = activeTag {
                let closesHere = !codeQuotesTag && closesBlock(line, tag)
                if let open = innerFence, !closesHere {
                    if isClosingFence(line, open) { innerFence = nil }
                    continue
                }
                if let found = fenceOpener(line), !closesHere {
                    innerFence = found.fence
                    codeQuotesTag = lookahead.quotesClosingTag(lines, from: index + 1, fence: found.fence, tag: tag)
                    continue
                }
                guard let rest = afterLeadingCloseTag(line, tag) ?? (endsWithCloseTag(line, tag) ? [] : nil) else { continue }
                line = rest
                activeTag = nil
                if line.trimmed.isEmpty { continue }
            }
            if let open = fence {
                out.append(line)
                if isClosingFence(line, open) { fence = nil }
                continue
            }
            if let found = fenceOpener(line) {
                fence = found.fence
                out.append(line)
                continue
            }
            if protocolTags.contains(where: { afterLeadingCloseTag(line, $0)?.trimmed.isEmpty == true }) {
                changed = true
                continue
            }
            guard let (tag, afterOpen) = openTag(line) else {
                out.append(line)
                continue
            }
            let lastFilled = out.lastIndex { !$0.trimmed.isEmpty }
            let previous = lastFilled.map { out[$0].trimmed }
            let rightAfterLeak = previous.map(isRoleHeader) == true
                || (afterBlock.map { at in lastFilled.map { $0 < at } ?? true } ?? false)
            let precededByHeader = previous.map { isRoleHeader($0) || isMarkerFirstLine($0) } ?? false
            let strongContext = strippedAny || precededByHeader || rightAfterLeak
            let trimmed = line.trimmed
            let open = "<\(tag)>", close = "</\(tag)>"
            let after = line[afterOpen...]
            let wake = after.trimmed
            let proven = trimmed.equalsIgnoringCase(open)
                || (trimmed.hasPrefixIgnoringCase(open) && endsWithCloseTag(trimmed, tag))
                || startsWithWake(wake) || (streaming && mayBecomeWake(wake))
                || after.hasPrefixIgnoringCase("[goat ") || after.hasPrefixIgnoringCase("<remote_reports>")
                || after.hasPrefixIgnoringCase("<remote_reports ")
            let readsAsProse = !rightAfterLeak && after.first?.properties.isWhitespace == true
                && after.findIgnoringCase(close) == nil
            var isStructural = proven || (strongContext && !readsAsProse)
            if !isStructural, !neverCloses.contains(tag) {
                isStructural = hasClosingTagAhead(lines, from: index + 1, tag: tag)
                if !isStructural { neverCloses.insert(tag) }
            }
            guard isStructural else {
                out.append(line)
                continue
            }
            strippedAny = true
            changed = true
            while out.last?.trimmed.isEmpty == true { out.removeLast() }
            if out.last.map(isRoleHeader) == true { out.removeLast() }
            afterBlock = out.count
            var cursor = line
            while true {
                guard let (next, nextAfter) = openTag(cursor) else {
                    if !cursor.trimmed.isEmpty { out.append(cursor) }
                    break
                }
                let body = cursor[nextAfter...]
                guard let closeAt = body.findIgnoringCase("</\(next)>") else {
                    activeTag = next
                    innerFence = nil
                    break
                }
                cursor = body[(closeAt + next.unicodeScalars.count + 3)...]
            }
        }
        if fence == nil, cutPartialTail(&out, afterBlock: afterBlock, streaming: streaming) { changed = true }
        var joined = String.UnicodeScalarView()
        var newlines = 0
        for scalar in out.joined(separator: ["\n"]) {
            newlines = scalar == "\n" ? newlines + 1 : 0
            if newlines <= 2 { joined.append(scalar) }
        }
        return (Scalars(Array(joined)).trimmed.string, changed)
    }
}

private extension ArraySlice where Element == Unicode.Scalar {
    var string: String {
        var view = String.UnicodeScalarView()
        view.append(contentsOf: self)
        return String(view)
    }

    var trimmedStart: Self { drop { $0.properties.isWhitespace } }
    var trimmed: Self { trimmedStart.trimmingEnd { $0.properties.isWhitespace } }

    func trimmingEnd(_ isDropped: (Unicode.Scalar) -> Bool) -> Self {
        var end = endIndex
        while end > startIndex, isDropped(self[end - 1]) { end -= 1 }
        return self[startIndex..<end]
    }

    func hasPrefix(_ prefix: String) -> Bool { starts(with: prefix.unicodeScalars) }

    /// ASCII case only, as Rust `eq_ignore_ascii_case`.
    func hasPrefixIgnoringCase(_ prefix: String) -> Bool {
        func lower(_ scalar: Unicode.Scalar) -> UInt32 {
            (65...90).contains(scalar.value) ? scalar.value + 32 : scalar.value
        }
        var index = startIndex
        for expected in prefix.unicodeScalars {
            guard index < endIndex, lower(self[index]) == lower(expected) else { return false }
            index += 1
        }
        return true
    }

    func equalsIgnoringCase(_ other: String) -> Bool {
        count == other.unicodeScalars.count && hasPrefixIgnoringCase(other)
    }

    func dropping(_ prefix: String) -> Self? {
        hasPrefix(prefix) ? dropFirst(prefix.unicodeScalars.count) : nil
    }

    func find(_ needle: String) -> Int? {
        var index = startIndex
        while index < endIndex {
            if self[index...].hasPrefix(needle) { return index }
            index += 1
        }
        return nil
    }

    func findIgnoringCase(_ needle: String) -> Int? {
        var index = startIndex
        while index < endIndex {
            if self[index...].hasPrefixIgnoringCase(needle) { return index }
            index += 1
        }
        return nil
    }
}

/// Swift copy of `crates/goat2-contracts/src/leaf_directives.rs`: a line that is only `::name{...}` is an engine's own
/// directive and nothing for a person, except the `::artifact-template{...}` that GOAT draws.
enum ThreadLeafDirectives {
    private static let supported = "artifact-template"

    static func strip(_ text: String, streaming: Bool) -> String {
        guard text.contains("::") || (streaming && text.hasSuffix(":")) else { return text }
        let lines = text.unicodeScalars.split(separator: "\n", omittingEmptySubsequences: false).map { String($0) }
        var fence: (mark: Character, length: Int)?
        var kept: [String] = []
        for (index, raw) in lines.enumerated() {
            let line = raw.unicodeScalars.last == "\r" ? String(raw.unicodeScalars.dropLast()) : raw
            let mark = fenceMark(line)
            if let open = fence {
                if let mark, mark.mark == open.mark, mark.length >= open.length, mark.rest.allSatisfy(\.isWhitespace) { fence = nil }
            } else if let mark {
                fence = (mark.mark, mark.length)
            } else if isDirective(line, isGrowing: streaming && index == lines.count - 1) {
                continue
            }
            kept.append(raw)
        }
        guard kept.count < lines.count else { return text }
        return kept.joined(separator: "\n").trimmingCharacters(in: .newlines)
    }

    private static func unindented(_ line: String) -> Substring? {
        let body = line.drop { $0 == " " }
        return line.count - body.count <= 3 ? body : nil
    }

    private static func fenceMark(_ line: String) -> (mark: Character, length: Int, rest: Substring)? {
        guard let body = unindented(line), let mark = body.first, mark == "`" || mark == "~" else { return nil }
        let length = body.prefix { $0 == mark }.count, rest = body.dropFirst(length)
        return length >= 3 && !(mark == "`" && rest.contains("`")) ? (mark, length, rest) : nil
    }

    /// While the line grows, also one that may still become a directive.
    private static func isDirective(_ line: String, isGrowing: Bool) -> Bool {
        guard let body = unindented(line) else { return false }
        guard body.hasPrefix("::") else { return isGrowing && body == ":" }
        let rest = body.dropFirst(2)
        let name = rest.prefix { $0.isASCII && ($0.isLowercase || $0.isNumber || $0 == "_" || $0 == "-") }
        let after = rest.dropFirst(name.count)
        guard let first = name.first else { return isGrowing && after.isEmpty }
        guard first.isLowercase else { return false }
        if after.isEmpty { return isGrowing }
        guard name != supported, after.first == "{" else { return false }
        if String(after).trimmingCharacters(in: .whitespaces).hasSuffix("}") { return true }
        return isGrowing && !after.contains("}")
    }
}
#endif
