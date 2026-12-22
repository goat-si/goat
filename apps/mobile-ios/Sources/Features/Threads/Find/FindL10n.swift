import Foundation

/// Locale-aware EN/KO copy for Conversation Find and History Search (`S2-P1-14`),
/// matching Android `values-ko/strings_w11f_voice_find.xml` and RN `ko.json` 1:1.
public enum FindL10n {
    public static func isKorean(_ locale: Locale = GoatL10n.activeLocale) -> Bool {
        GoatL10n.isKoreanLocale(locale)
    }

    public static func findInThread(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "스레드에서 찾기" : "Find in thread"
    }

    public static func findInConversation(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "대화에서 찾기" : "Find in conversation"
    }

    public static func previousMatch(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "이전 결과" : "Previous match"
    }

    public static func nextMatch(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "다음 결과" : "Next match"
    }

    public static func closeFind(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "찾기 닫기" : "Close find"
    }

    public static func matchOf(index: Int, total: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "\(total)개 중 \(index)번째" : "Match \(index) of \(total)"
    }

    public static func noMatches(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "일치하는 항목 없음" : "No matches"
    }

    public static func noResultsInLoadedMessages(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "불러온 메시지에 결과 없음" : "No results in loaded messages"
    }

    public static func noResults(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "결과 없음" : "No results"
    }

    public static func searchingLoadedMessages(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "불러온 메시지에서 찾는 중" : "Searching loaded messages"
    }

    public static func loading(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "불러오는 중…" : "Loading…"
    }

    public static func loadOlder(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "이전 메시지 불러오기" : "Load older"
    }

    public static func searchHistory(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "기록 검색" : "Search history"
    }

    public static func close(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "닫기" : "Close"
    }

    public static func searchPastMessages(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "지난 메시지 검색" : "Search past messages"
    }

    public static func scopeThisThread(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "이 스레드" : "This thread"
    }

    public static func scopeThisChat(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "이 채팅" : "This chat"
    }

    public static func scopeSubtree(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "하위 트리" : "Subtree"
    }

    public static func scopeAllChats(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "모든 채팅" : "All chats"
    }

    public static func localizedThisLabel(_ raw: String, locale: Locale = GoatL10n.activeLocale) -> String {
        guard isKorean(locale) else { return raw }
        switch raw {
        case "This thread": return scopeThisThread(locale: locale)
        case "This chat": return scopeThisChat(locale: locale)
        default: return raw
        }
    }

    public static func searchedThisComputerOnly(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "이 컴퓨터만 검색했습니다." : "Searched this computer only."
    }

    public static func searching(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "검색 중…" : "Searching…"
    }

    public static func searchHistoryFailed(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "기록을 검색하지 못했습니다. 다시 시도" : "Couldn't search history. Try again"
    }

    public static func sourceYou(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "나" : "You"
    }

    public static func sourceAssistant(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "어시스턴트" : "Assistant"
    }

    public static func sourceTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        isKorean(locale) ? "제목" : "Title"
    }
}
