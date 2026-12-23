import Foundation

/// Phrases of the pull request detail that depend on a count or on what the provider calls a change request.
extension ForgeText {
    /// "pull request" or "merge request", as the provider calls it.
    static func term(_ singular: String?, locale: Locale = GoatL10n.activeLocale) -> String {
        (singular?.lowercased() == "merge request" ? termMergeRequest : termPullRequest).string(locale)
    }

    static func fileCount(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        count == 1 ? oneFile.string(locale) : manyFiles.format(locale, "\(count)")
    }

    static func checkCount(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        count == 1 ? oneCheck.string(locale) : manyChecks.format(locale, "\(count)")
    }

    static func commentCount(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        count == 1 ? oneComment.string(locale) : manyComments.format(locale, "\(count)")
    }

    /// A sentence that starts with the change request, with its first letter in upper case.
    func sentence(_ term: String, locale: Locale = GoatL10n.activeLocale) -> String {
        let text = format(locale, term)
        return text.prefix(1).uppercased() + text.dropFirst()
    }
}

extension PrCheckRollupState {
    func localizedLabel(_ locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .empty: ForgeText.checksNone.string(locale)
        case .passing: ForgeText.checksPassing.string(locale)
        case .pending: ForgeText.checksRunning.string(locale)
        case .failing: ForgeText.checksFailing.string(locale)
        case .cancelled: ForgeText.checksCancelled.string(locale)
        }
    }
}
