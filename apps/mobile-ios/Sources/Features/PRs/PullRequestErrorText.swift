import Foundation

/// The words of a failed pull request call, for the screen. The error keeps its English, which code reads to tell an offline
/// computer from a refusal. Text of the provider itself stays as it came.
enum PullRequestErrorText {
    static func message(_ error: any Error, locale: Locale? = nil) -> String {
        shown((error as? any LocalizedError)?.errorDescription ?? error.localizedDescription, of: error, locale: locale)
    }

    static func message(_ error: any Error, fallback: String, locale: Locale? = nil) -> String {
        let text = message(error, locale: locale)
        return text.isEmpty ? fallback : text
    }

    /// The raw text of an error, trimmed and translated where its words are GOAT's.
    static func shown(_ raw: String, of error: any Error, locale: Locale? = nil) -> String {
        if let own = connectionText(error, locale) { return own }
        return translated(raw.trimmingCharacters(in: .whitespacesAndNewlines), locale)
    }

    /// The same for an error that arrives as text only.
    static func known(_ text: String, locale: Locale? = nil) -> String {
        translated(text.trimmingCharacters(in: .whitespacesAndNewlines), locale)
    }

    private static func connectionText(_ error: any Error, _ locale: Locale?) -> String? {
        switch error as? GoatCoreError {
        case .environmentOffline(let id):
            guard let name = GoatMachineNameDirectory.shared.name(for: id) else {
                return GoatL10n.sourceText("This machine is offline.", locale: locale)
            }
            return GoatL10n.sourceText("\(name) is offline.", locale: locale)
        case .authExpired(let id):
            guard let name = GoatMachineNameDirectory.shared.name(for: id) else {
                return GoatL10n.sourceText("Your session with this machine expired. Pair again or sign in to reconnect.", locale: locale)
            }
            return GoatL10n.sourceText("Your session with \(name) expired. Pair again or sign in to reconnect.", locale: locale)
        case .transportBackpressure:
            return GoatL10n.sourceText("Connection is busy right now. Please try again in a moment.", locale: locale)
        case .remoteOutdated:
            return GoatL10n.sourceText("The remote machine needs an update.", locale: locale)
        default:
            return nil
        }
    }

    private static func translated(_ text: String, _ locale: Locale?) -> String {
        guard GoatSupportedLocale.resolve(from: locale ?? GoatL10n.activeLocale) != .en else { return text }
        // The computer sends some of its sentences in lower case and without a full stop.
        let sentence = text.prefix(1).uppercased() + text.dropFirst() + (text.hasSuffix(".") ? "" : ".")
        if knownSentences.contains(sentence) { return GoatL10n.sourceText(GoatL10nSourceText(stringLiteral: sentence), locale: locale) }
        if let id = value(in: text, between: "The environment ", and: " did not respond to the PR request.") {
            return GoatL10n.sourceText("\(GoatMachineNameDirectory.shared.name(for: id) ?? id) did not respond to the PR request.", locale: locale)
        }
        if let name = value(in: text, between: "Pair directly with ", and: " to list its pull requests.") {
            return GoatL10n.sourceText("Pair directly with \(name) to list its pull requests.", locale: locale)
        }
        if let name = value(in: text, between: "Your session with ", and: " expired. Pair again or sign in to reconnect.") {
            return GoatL10n.sourceText("Your session with \(name) expired. Pair again or sign in to reconnect.", locale: locale)
        }
        if let name = value(in: text, between: "", and: " is offline.") {
            return GoatL10n.sourceText("\(name) is offline.", locale: locale)
        }
        return text
    }

    private static func value(in text: String, between start: String, and end: String) -> String? {
        guard text.hasPrefix(start), text.hasSuffix(end), text.count > start.count + end.count else { return nil }
        return String(text.dropFirst(start.count).dropLast(end.count))
    }

    /// Sentences of the computer (crates/goat2-host-forge) and of this app's own client.
    static let knownSentences: Set<String> = [
        "Pull request or repository not found.", "Forge CLI request failed.", "Forge CLI command failed.",
        "Forge CLI could not be started.", "Forge authentication is missing or changed.", "Forge access forbidden.",
        "Forge rate limit reached.", "Forge temporarily unavailable.", "Pull request creation is unsupported for this provider.",
        "A pull request for this branch already exists.", "GitHub CLI (gh) is not installed.", "GitHub CLI credential unavailable.",
        "No forge credential is configured.", "Workspace folder is unavailable.", "Invalid pull request input.",
        "The pull request head moved while checking out; try again.",
        "The pull request head changed while it was being fetched; try again.", "Failed to parse forge pull request response.",
        "Forge returned an invalid pull request URL.", "Forge response could not be verified.",
        "No project workspace is available on this host for pull requests.",
        "Pull requests on a remote peer require an active thread on that machine.",
        "Review guides are not supported on this host yet.", "Stack merge is not supported over mobile WebSocket.",
        "Editing review summaries is not supported by the forge wire contract.",
        "Reply was posted, but the updated discussion could not be reloaded.", "Check run has no log URL.",
        "At least one assignee is required.", "Base branch name must not be empty.",
        "This machine is offline.", "Your session with this machine expired. Pair again or sign in to reconnect.",
        "Connection is busy right now. Please try again in a moment.", "The remote machine needs an update.",
    ]
}
