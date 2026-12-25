import Foundation

/// The Korean interface has one word for one thing: 기기 for a computer, 모바일 기기 for a phone or simulator, 새 대화 for a
/// chat a person starts. A person who learned the former words still finds every page with them. The web app has the same
/// table in `apps/web/src/palette/formerKoreanWords.ts`.
enum FormerKoreanWords {
    private static let table: [(former: String, current: String)] = [
        ("새 ?(?:스레드|채팅)", "새 대화"),
        ("스레드|채팅", "대화"),
        ("머신", "기기"),
        ("디바이스", "모바일 기기"),
    ]

    /// The query in today's words, or nil when it holds none of the former ones.
    static func inCurrentWords(_ query: String) -> String? {
        let typed = query.precomposedStringWithCanonicalMapping
        let current = table.reduce(typed) { text, pair in
            text.replacingOccurrences(of: pair.former, with: pair.current, options: .regularExpression)
        }
        return current == typed ? nil : current
    }
}
