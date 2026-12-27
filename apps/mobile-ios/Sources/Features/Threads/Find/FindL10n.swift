import Foundation

/// Locale-aware EN/KO copy for Conversation Find and History Search (`S2-P1-14`),
/// matching Android `values-ko/strings_w11f_voice_find.xml` and RN `ko.json` 1:1.
public enum FindL10n {
    public static func isKorean(_ locale: Locale = GoatL10n.activeLocale) -> Bool {
        GoatL10n.isKoreanLocale(locale)
    }

    public static func findInThread(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Find in thread", locale: locale)
    }

    public static func findInConversation(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Find in conversation", locale: locale)
    }

    public static func previousMatch(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Previous match", locale: locale)
    }

    public static func nextMatch(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Next match", locale: locale)
    }

    public static func closeFind(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Close find", locale: locale)
    }

    public static func matchOf(index: Int, total: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Match \(index) of \(total)", locale: locale)
    }

    public static func noMatches(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("No matches", locale: locale)
    }

    public static func noResultsInLoadedMessages(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("No results in loaded messages", locale: locale)
    }

    public static func noResults(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("No results", locale: locale)
    }

    public static func searchingLoadedMessages(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Searching loaded messages", locale: locale)
    }

    public static func loading(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Loading…", locale: locale)
    }

    public static func loadOlder(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Load older", locale: locale)
    }

    public static func searchHistory(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Search history", locale: locale)
    }

    public static func close(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Close", locale: locale)
    }

    public static func searchPastMessages(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Search past messages", locale: locale)
    }

    public static func scopeThisThread(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("This thread", locale: locale)
    }

    public static func scopeThisChat(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("This chat", locale: locale)
    }

    public static func scopeSubtree(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Subtree", locale: locale)
    }

    public static func scopeAllChats(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("All chats", locale: locale)
    }

    public static func localizedThisLabel(_ raw: String, locale: Locale = GoatL10n.activeLocale) -> String {
        switch raw {
        case "This thread": return scopeThisThread(locale: locale)
        case "This chat": return scopeThisChat(locale: locale)
        default: return raw
        }
    }

    public static func searchedThisComputerOnly(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Searched this computer only.", locale: locale)
    }

    public static func searching(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Searching…", locale: locale)
    }

    public static func searchHistoryFailed(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Couldn't search history. Try again", locale: locale)
    }

    public static func sourceYou(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("You", locale: locale)
    }

    public static func sourceAssistant(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Assistant", locale: locale)
    }

    public static func sourceTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.sourceText("Title", locale: locale)
    }
}
