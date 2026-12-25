#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for `composer_scoring.rs` where the Rust core is not linked, which is only `swift test` on a Mac. The app never
// compiles this part. It has the generated names. `ComposerScoringVectorTests` replays the vectors of the Rust tests.

struct FfiWeightedSearchField: Sendable, Equatable, Hashable {
    var text: String
    var weight: Double
}

func composerScoreTriggerFields(
    rawQuery: String, primary: String, aliases: [String], secondary: [FfiWeightedSearchField]
) -> Double? {
    let words = ComposerScoringStandIn.fold(rawQuery).split(whereSeparator: \.isWhitespace).map(String.init)
    guard !words.isEmpty else { return 0.5 }
    let fields = [(primary, 1.0)] + aliases.map { ($0, 0.96) }
        + secondary.filter { $0.weight.isFinite && $0.weight > 0 }.map { ($0.text, $0.weight) }
    func best(_ token: String) -> Double? {
        fields.compactMap { text, weight in ComposerScoringStandIn.score(text, token).map { $0 * weight } }.max()
    }
    let phrase = best(words.joined(separator: " "))
    guard words.count > 1 else { return phrase }
    let scores = words.compactMap(best)
    guard scores.count == words.count else { return nil }
    let average = scores.reduce(0, +) / Double(words.count) * 0.94
    return phrase.map { max($0, average) } ?? average
}

private enum ComposerScoringStandIn {
    static let initials = Array("ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ".unicodeScalars)
    static let markers = Set(" -_/.:\\".utf16)

    static func fold(_ text: String) -> String {
        let bare = text.decomposedStringWithCanonicalMapping.unicodeScalars.filter { !(0x0300...0x036F).contains($0.value) }
        return String(String.UnicodeScalarView(bare)).precomposedStringWithCanonicalMapping
            .lowercased(with: Locale(identifier: "en_US_POSIX"))
    }

    static func score(_ raw: String, _ token: String) -> Double? {
        let query = token.unicodeScalars.filter { !$0.properties.isWhitespace }
        if !query.isEmpty, query.allSatisfy(initials.contains) { return initialsScore(raw, Array(query)) }
        let value = Array(fold(raw).utf16), wanted = Array(token.utf16)
        guard !value.isEmpty, !wanted.isEmpty else { return nil }
        if value == wanted { return 1 }
        if value.starts(with: wanted) { return 0.92 }
        let inner = innerScore(value, wanted)
        let acronym = acronym(raw)
        guard acronym.unicodeScalars.count >= 2, Array(acronym.utf16).starts(with: wanted) else { return inner }
        return max(inner ?? 0, 0.78)
    }

    static func initialsScore(_ raw: String, _ query: [Unicode.Scalar]) -> Double? {
        let value = raw.precomposedStringWithCanonicalMapping.unicodeScalars.filter { !$0.properties.isWhitespace }.map {
            (0xAC00...0xD7A3).contains($0.value) ? initials[Int($0.value - 0xAC00) / 588] : $0
        }
        if value == query { return 0.92 }
        if value.starts(with: query) { return 0.84 }
        return position(of: query, in: value) == nil ? nil : 0.72
    }

    static func innerScore(_ value: [UInt16], _ query: [UInt16]) -> Double? {
        guard value.count >= query.count else { return nil }
        let penalty = min(64, value.count - query.count)
        let boundary = value.indices.first { markers.contains(value[$0]) && value[($0 + 1)...].starts(with: query) }
        let base: Int
        if let boundary {
            base = 4 + (boundary + 1) * 2 + penalty
        } else if let at = position(of: query, in: value) {
            base = 10 + at * 2 + penalty
        } else if let fuzzy = subsequence(value, query) {
            base = 40 + fuzzy + penalty
        } else {
            return nil
        }
        switch base {
        case ..<4: return 0.9
        case ..<10: return 0.82
        case ..<40: return 0.62
        default: return max(0.25, 0.5 - Double(base - 40) * 0.005)
        }
    }

    static func subsequence(_ value: [UInt16], _ query: [UInt16]) -> Int? {
        var next = 0, first = 0, previous = 0, gap = 0
        for (at, unit) in value.enumerated() where unit == query[next] {
            if next == 0 { first = at } else { gap += at - previous - 1 }
            previous = at
            next += 1
            if next == query.count { return first * 2 + gap * 3 + at - first + 1 - query.count }
        }
        return nil
    }

    static func position<Unit: Equatable>(of query: [Unit], in value: [Unit]) -> Int? {
        guard value.count >= query.count else { return nil }
        return (0...(value.count - query.count)).first { value[$0...].starts(with: query) }
    }

    static func acronym(_ raw: String) -> String {
        func separates(_ scalar: Unicode.Scalar) -> Bool { scalar.properties.isWhitespace || "-_./\\:()[]".unicodeScalars.contains(scalar) }
        var out = String.UnicodeScalarView(), previous: Unicode.Scalar?
        for scalar in raw.precomposedStringWithCanonicalMapping.unicodeScalars {
            let starts = previous.map { separates($0) || (("A"..."Z").contains(scalar) && ("a"..."z").contains($0)) } ?? true
            if starts, !separates(scalar), let letter = fold(String(scalar)).unicodeScalars.first { out.append(letter) }
            previous = scalar
        }
        return String(out)
    }
}
#endif
