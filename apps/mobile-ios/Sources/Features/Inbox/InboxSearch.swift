import Foundation

/// True when the query is in the thread's title, the request's text or the machine's name (Android `InboxSearch.kt`).
/// A blank query matches every request.
func inboxMatchesSearch(_ item: InboxDecisionItem, query: String, threadLabel: String, machineLabel: String) -> Bool {
    let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !needle.isEmpty else { return true }
    let fields = [
        threadLabel, item.threadTitle, machineLabel, item.title, item.summary, inboxItemTitle(item),
        item.approval?.detail, item.approval?.reason, item.approval?.appName,
    ] + item.questions.map(\.question)
    return fields.contains { $0?.range(of: needle, options: [.caseInsensitive, .diacriticInsensitive]) != nil }
}

enum InboxSearchCopy {
    private static func text(_ english: GoatL10nSourceText, _ korean: String, _ locale: Locale) -> String {
        GoatL10n.sourceText(english, ko: korean, locale: locale)
    }

    static func placeholder(_ locale: Locale) -> String { text("Search requests", "요청 검색", locale) }

    /// The empty result of a search. Its button clears the search and keeps the machine and type filters.
    static func noMatch(_ locale: Locale) -> InboxNoMatchRecovery {
        InboxNoMatchRecovery(
            title: text("No matching requests", "일치하는 요청 없음", locale),
            detail: text("No request here matches your search.", "검색어와 일치하는 요청이 없습니다.", locale),
            buttonTitle: text("Clear search", "검색 지우기", locale),
            clearsMachineFilter: false
        )
    }
}
