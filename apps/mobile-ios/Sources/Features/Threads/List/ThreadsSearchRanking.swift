import Foundation

/// RN thread-list search order for native rows.
///
/// buildThreadListV2Items folds the query and ranks listed threads with rankSearchItems and
/// scoreThreadSearch, passing picks: false (apps/mobile/src/features/threads/threadListV2.ts).
/// Constants, match classes and tie-breaks follow packages/shared/src/paletteSearch.ts.
///
/// Subject fields ThreadSummary does not carry stay empty, so they never change a score:
/// - branch
/// - pullRequests (number, title, and reference URLs)
/// - activityAt (epoch milliseconds). `updatedAt` now arrives, but RN's recency boost is not ported here.
/// - opens (openedAt, score, palette picks) and this device's local open map
///
/// previewText is not a ThreadSearchSubject field. RN ranks message hits on a separate path.
///
/// Fields that are present: title, id (reference match only), the project folder label as projectTitle, and
/// machineName as environmentLabel. Both names use RN's context weight 0.25. RN's list passes
/// projectTitle null and sets an environment label only when two or more environments exist. A
/// native row always has the strings and has no environment count, so a non-empty project or
/// machine name is searchable.
public enum ThreadsSearchRanking {
    /// Folded, whitespace-collapsed query. Empty when nothing remains to match.
    public static func fold(_ query: String) -> String {
        ThreadsSearchRankingText.foldQuery(query)
    }

    /// Matching threads only, in RN rank order. An empty folded query matches nothing.
    /// now is the RN nowMs input. Without activityAt or opens, use does not reorder ties.
    public static func rank(_ threads: [ThreadSummary], query: String, now: Date) -> [ThreadSummary] {
        let folded = fold(query)
        if folded.isEmpty { return [] }
        let narrowed = fieldQuery(folded)
        let nowMs = now.timeIntervalSince1970 * 1000
        func collect(_ typos: Bool) -> [Scored] {
            threads.compactMap { thread in
                score(thread, query: folded, fieldQuery: narrowed, nowMs: nowMs, typos: typos).map {
                    Scored(thread: thread, match: $0)
                }
            }
        }
        var found = collect(false)
        // Typos run only when nothing matched at a word start.
        if !found.contains(where: \.match.strong) { found = collect(true) }
        return found.sorted { left, right in
            let a = left.match
            let b = right.match
            if a.wordClass != b.wordClass { return a.wordClass > b.wordClass }
            if a.klass != b.klass { return a.klass > b.klass }
            if a.wholeWords != b.wholeWords { return a.wholeWords && !b.wholeWords }
            if a.score != b.score { return a.score > b.score }
            return false
        }.map(\.thread)
    }

    private struct Match {
        var score: Double
        var klass: Int
        var wordClass: Int
        var wholeWords: Bool
        var strong: Bool
    }

    private struct Scored {
        var thread: ThreadSummary
        var match: Match
    }

    /// RN threadFieldQuery: drop a typed pull-request prefix, a leading hash, and worktree prefixes.
    private static func fieldQuery(_ query: String) -> String {
        stripFlatWorktree(stripLeadingWorktree(stripHash(stripPull(query))))
    }

    private static func score(
        _ thread: ThreadSummary,
        query: String,
        fieldQuery: String,
        nowMs: Double,
        typos: Bool
    ) -> Match? {
        var weighted = [ThreadsSearchRankingText.WeightedField(value: thread.title, weight: 1, midWord: true)]
        if let project = thread.projectLabel {
            weighted.append(.init(value: project, weight: 0.25, context: true))
        }
        if !thread.machineName.isEmpty {
            weighted.append(.init(value: thread.machineName, weight: 0.25, context: true))
        }
        let fieldMatch = ThreadsSearchRankingText.match(query: fieldQuery, fields: weighted, typos: typos)
        let reference = fieldMatch == nil ? referenceMatch(query, id: thread.id) : nil
        guard let hit = fieldMatch ?? reference else { return nil }
        let spread = !hit.titleMatched && reference == nil && fieldQuery.contains(" ")
        if spread && !explains(thread, query: fieldQuery, typos: typos) { return nil }
        let klass = matchClass(hit.quality)
        return Match(
            score: hit.quality * usageBoost(nowMs: nowMs),
            klass: klass,
            wordClass: min(klass, 2),
            wholeWords: hit.wholeWords,
            strong: hit.strong
        )
    }

    /// RN matchReference. Eight or more characters, and a prefix unless the query contains a digit.
    private static func referenceMatch(_ query: String, id: String) -> ThreadsSearchRankingText.FieldsMatch? {
        let queryNS = query as NSString
        let folded = id.lowercased()
        let idNS = folded as NSString
        if queryNS.length < 8 || idNS.length == 0 { return nil }
        let at = idNS.range(of: query, options: .literal).location
        let idIsPrefix = queryNS.length >= idNS.length
            && (queryNS.substring(to: idNS.length) as NSString).compare(folded, options: .literal) == .orderedSame
            && notCut(queryNS, idNS.length)
        let matched = containsDigit(query)
            ? (at != NSNotFound && notCut(idNS, at + queryNS.length)) || idIsPrefix
            : at == 0
        guard matched else { return nil }
        return .init(quality: 0.6, wholeWords: false, strong: true, titleMatched: false)
    }

    /// Multi-word matches the title does not show must sit in one other field, or in the words left
    /// after the project and machine names take theirs.
    private static func explains(_ thread: ThreadSummary, query: String, typos: Bool) -> Bool {
        let names = [thread.projectLabel ?? "", thread.machineName].filter { !$0.isEmpty }
        func holds(_ text: String, _ part: String) -> Bool {
            ThreadsSearchRankingText.match(query: part, fields: [.init(value: text, weight: 1)], typos: typos) != nil
        }
        if names.contains(where: { holds($0, query) }) { return true }
        let rest = query.split(separator: " ", omittingEmptySubsequences: true)
            .map(String.init)
            .filter { token in !names.contains { holds($0, token) } }
            .joined(separator: " ")
        guard !rest.isEmpty, rest != query else { return false }
        return names.contains { holds($0, rest) }
    }

    /// RN threadUsageBoost. Missing activity and opens leave the boost at 1, so ties keep input order.
    private static func usageBoost(nowMs: Double) -> Double {
        let activityAt: Double? = nil
        let openScore: Double? = nil
        let openedAt: Double? = nil
        let recency = activityAt.map { decay(nowMs - $0) } ?? 0
        let opens = openScore.map { $0 * decay(nowMs - (openedAt ?? nowMs)) } ?? 0
        return min(2.5, 1 + recency + 0.5 * log2(1 + opens))
    }

    private static func decay(_ ageMs: Double) -> Double {
        pow(2, -max(0, ageMs) / (14.0 * 24 * 60 * 60 * 1000))
    }

    /// Whole name 3, word start 2, typo or joined words 1, inside a word 0.
    private static func matchClass(_ quality: Double) -> Int {
        if quality >= 1.5 { return 3 }
        if quality >= 0.7 { return 2 }
        if quality >= 0.4 { return 1 }
        return 0
    }

    private static func stripPull(_ query: String) -> String {
        for prefix in ["pull request", "pull", "pr"] {
            guard query.hasPrefix(prefix) else { continue }
            var rest = query.dropFirst(prefix.count)
            while let first = rest.first, isQuerySpace(first) { rest.removeFirst() }
            if rest.first == "#" {
                let after = rest.dropFirst()
                if let digit = after.first, isASCIIDigit(digit) { return String(rest) }
            } else if let digit = rest.first, isASCIIDigit(digit) {
                return String(rest)
            }
        }
        return query
    }

    private static func stripHash(_ query: String) -> String {
        guard query.first == "#" else { return query }
        var rest = query.dropFirst()
        while let first = rest.first, isQuerySpace(first) { rest.removeFirst() }
        return String(rest)
    }

    private static func stripLeadingWorktree(_ query: String) -> String {
        for prefix in ["t3code", "goat2", "goat", "t3"] {
            let slash = prefix + "/"
            if query.hasPrefix(slash) {
                let rest = query.dropFirst(slash.count)
                if let first = rest.first, !isQuerySpace(first) { return String(rest) }
            }
            let hyphen = prefix + "-"
            if query.hasPrefix(hyphen) {
                let rest = String(query.dropFirst(hyphen.count))
                if rest.count == 8 && rest.allSatisfy(isHex) { return rest }
            }
        }
        return query
    }

    private static func stripFlatWorktree(_ query: String) -> String {
        let chars = Array(query)
        let prefixes = ["t3code", "goat2", "goat", "t3"].map(Array.init)
        var out: [Character] = []
        var index = 0
        while index < chars.count {
            let boundary = index == 0 || chars[index - 1] == " "
            if boundary, let skip = flatSkip(chars, index, prefixes) {
                index += skip
                continue
            }
            out.append(chars[index])
            index += 1
        }
        return String(out)
    }

    private static func flatSkip(_ chars: [Character], _ start: Int, _ prefixes: [[Character]]) -> Int? {
        for prefix in prefixes {
            let hyphen = start + prefix.count
            guard hyphen < chars.count, Array(chars[start..<hyphen]) == prefix, chars[hyphen] == "-" else { continue }
            var cursor = hyphen + 1
            var hex = 0
            while cursor < chars.count && hex < 8 && isHex(chars[cursor]) {
                cursor += 1
                hex += 1
            }
            if hex >= 1 && (cursor == chars.count || chars[cursor] == " ") { return prefix.count + 1 }
        }
        return nil
    }

    private static func notCut(_ text: NSString, _ end: Int) -> Bool {
        if end < 0 || end >= text.length { return true }
        guard let scalar = Unicode.Scalar(text.character(at: end)) else { return true }
        return !isNumberCategory(scalar)
    }

    private static func containsDigit(_ text: String) -> Bool {
        (text as NSString).length > 0 && text.unicodeScalars.contains(where: isNumberCategory)
    }

    private static func isNumberCategory(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.properties.generalCategory {
        case .decimalNumber, .letterNumber, .otherNumber: return true
        default: return false
        }
    }

    private static func isASCIIDigit(_ character: Character) -> Bool {
        character.unicodeScalars.allSatisfy { ("0"..."9").contains($0) }
    }

    private static func isHex(_ character: Character) -> Bool {
        character.unicodeScalars.allSatisfy { ("0"..."9").contains($0) || ("a"..."f").contains($0) }
    }

    private static func isQuerySpace(_ character: Character) -> Bool {
        character.isWhitespace || character.isNewline
    }
}
