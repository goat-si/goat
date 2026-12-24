import Foundation

public enum PullRequestsListLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded
    case failed(String)
}

public extension PrCheckConclusion {
    /// Clean human-readable label for CI check conclusions (never raw camelCase strings like `Timedout`).
    var displayLabel: String { displayLabel(GoatL10n.activeLocale) }

    func displayLabel(_ locale: Locale) -> String {
        switch self {
        case .success: return GoatL10n.sourceText("Passed", locale: locale)
        case .failure: return GoatL10n.sourceText("Failed", locale: locale)
        case .neutral: return GoatL10n.sourceText("Neutral", locale: locale)
        case .cancelled: return GoatL10n.sourceText("Cancelled", locale: locale)
        case .timedOut: return GoatL10n.sourceText("Timed out", locale: locale)
        case .skipped: return GoatL10n.sourceText("Skipped", locale: locale)
        case .actionRequired: return GoatL10n.sourceText("Action required", locale: locale)
        case .pending: return GoatL10n.sourceText("Pending", locale: locale)
        }
    }
}

/// RN `PullRequestsScreen` empty states (`PullRequestsScreen.tsx:435-467`).
public enum PullRequestListEmptyReason: Sendable, Equatable {
    case error(String)
    case connectEnvironment
    case environmentOffline
    case unavailableForProject
    case noRepositories
    case noSearchResults
    case noMatchingPullRequests

    public var title: String { title(GoatL10n.activeLocale) }

    func title(_ locale: Locale) -> String {
        switch self {
        case .error:
            return GoatL10n.sourceText("Couldn't load pull requests", locale: locale)
        case .connectEnvironment:
            return GoatL10n.sourceText("Connect an environment", locale: locale)
        case .environmentOffline:
            return GoatL10n.sourceText("Environment offline", locale: locale)
        case .unavailableForProject:
            return GoatL10n.sourceText("Pull requests are unavailable for this project.", locale: locale)
        case .noRepositories:
            return GoatL10n.sourceText("No repositories found", locale: locale)
        case .noSearchResults:
            return GoatL10n.sourceText("No results", locale: locale)
        case .noMatchingPullRequests:
            return GoatL10n.sourceText("No matching pull requests", locale: locale)
        }
    }

    public var detail: String { detail(GoatL10n.activeLocale) }

    func detail(_ locale: Locale) -> String {
        switch self {
        case .error(let message):
            return message
        case .connectEnvironment:
            return GoatL10n.sourceText("Add an environment in Settings to browse its pull requests.", locale: locale)
        case .environmentOffline:
            return GoatL10n.sourceText("Reconnect to load pull requests that aren't saved on this device.", locale: locale)
        case .unavailableForProject:
            return GoatL10n.sourceText("No supported Git remote found for this project.", locale: locale)
        case .noRepositories:
            return GoatL10n.sourceText("None of the selected environments' projects have a supported Git repository.", locale: locale)
        case .noSearchResults, .noMatchingPullRequests:
            return GoatL10n.sourceText("Pull requests from the selected environments' projects appear here.", locale: locale)
        }
    }

    public var symbolName: String {
        switch self {
        case .error:
            return "exclamationmark.triangle"
        case .connectEnvironment:
            return "desktopcomputer"
        case .environmentOffline:
            return "wifi.slash"
        case .unavailableForProject, .noRepositories:
            return "folder"
        case .noSearchResults:
            return "magnifyingglass"
        case .noMatchingPullRequests:
            return "arrow.triangle.pull"
        }
    }
}

public enum PullRequestListRowContextAction: String, Sendable, Equatable, Hashable {
    case open
    case requestReview
    case ready
    case draft
    case close
    case reopen
    case copyLink
    case openOnProvider
}

public struct PendingPullRequestListConfirmation: Identifiable, Sendable, Equatable {
    public let entry: PullRequestListEntry
    public let mutation: PullRequestMutationAction

    public init(entry: PullRequestListEntry, mutation: PullRequestMutationAction) {
        self.entry = entry
        self.mutation = mutation
    }

    public var id: String {
        "\(entry.id):\(actionKey)"
    }

    private var actionKey: String {
        switch mutation {
        case .close: return "close"
        case .reopen: return "reopen"
        case .ready: return "ready"
        case .draft: return "draft"
        default: return "other"
        }
    }

    public var actionTitle: String {
        switch mutation {
        case .close:
            return PullRequestListFormatting.closeLabel(for: entry)
        case .reopen:
            return PullRequestListFormatting.reopenLabel(for: entry)
        case .ready:
            return GoatL10n.sourceText("Mark ready for review")
        case .draft:
            return GoatL10n.sourceText("Convert to draft")
        default:
            return GoatL10n.sourceText("Update")
        }
    }

    public var dialogTitle: String {
        "\(actionTitle)?"
    }

    public var dialogMessage: String {
        "#\(entry.number) · \(entry.title)"
    }

    public var isDestructive: Bool {
        if case .close = mutation { return true }
        return false
    }
}

public struct PullRequestListAlert: Identifiable, Sendable, Equatable {
    public let id: String
    public let title: String
    public let message: String

    public init(id: String = UUID().uuidString, title: String, message: String) {
        self.id = id
        self.title = title
        self.message = message
    }
}

/// Captures the active list filter scope compared against saved views (`PullRequestSavedViewsMenu.tsx:17`).
public struct PullRequestSavedViewScope: Sendable, Equatable {
    public let environmentId: String?
    public let controls: PullRequestListControls
    public let query: String

    public init(environmentId: String?, controls: PullRequestListControls, query: String) {
        self.environmentId = environmentId
        self.controls = controls
        self.query = query.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public func matches(_ view: PullRequestSavedView) -> Bool {
        view.environmentId == environmentId
            && view.controls == controls
            && view.query.trimmingCharacters(in: .whitespacesAndNewlines) == query
    }
}

public enum PullRequestSavedViewNameError: Sendable, Equatable {
    case empty
    case tooLong
    case duplicate

    public var message: String {
        switch self {
        case .empty:
            return GoatL10n.sourceText("Enter a name for this view.")
        case .tooLong:
            return GoatL10n.sourceText("Use 80 characters or fewer.")
        case .duplicate:
            return GoatL10n.sourceText("A view with this name already exists.")
        }
    }
}

public enum PullRequestListFormatting {
    public static func openLabel(for entry: PullRequestListEntry) -> String {
        entry.changeRequestSingular.lowercased() == "merge request"
            ? GoatL10n.sourceText("Open merge request")
            : GoatL10n.sourceText("Open pull request")
    }

    public static func closeLabel(for entry: PullRequestListEntry) -> String {
        entry.changeRequestSingular.lowercased() == "merge request"
            ? GoatL10n.sourceText("Close merge request")
            : GoatL10n.sourceText("Close pull request")
    }

    public static func reopenLabel(for entry: PullRequestListEntry) -> String {
        entry.changeRequestSingular.lowercased() == "merge request"
            ? GoatL10n.sourceText("Reopen merge request")
            : GoatL10n.sourceText("Reopen pull request")
    }

    public static func openOnProviderLabel(for entry: PullRequestListEntry) -> String {
        let trimmed = entry.providerName.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? GoatL10n.sourceText("Open in browser") : GoatL10n.sourceText("Open on \(trimmed)")
    }

    public static func distinctIgnoringCase(_ values: [String]) -> [String] {
        var seen = Set<String>()
        var output: [String] = []
        for value in values {
            let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            let key = trimmed.lowercased()
            if seen.insert(key).inserted {
                output.append(trimmed)
            }
        }
        return output
    }

    public static func validateSavedViewName(
        _ raw: String,
        existing: [PullRequestSavedView],
        excludingID: String? = nil
    ) -> PullRequestSavedViewNameError? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return .empty }
        if trimmed.count > PullRequestPreferencesStore.maxViewNameLength { return .tooLong }
        let duplicate = existing.contains {
            $0.id != excludingID && $0.name.caseInsensitiveCompare(trimmed) == .orderedSame
        }
        return duplicate ? .duplicate : nil
    }
}

extension PrState {
    /// The status word a row speaks.
    var localizedWord: String {
        switch self {
        case .open: ForgeText.statusOpen.string(GoatL10n.activeLocale)
        case .draft: GoatL10n.string(.prStatusDraft)
        case .merged: GoatL10n.string(.prStatusMerged)
        case .closed: GoatL10n.string(.prStatusClosed)
        }
    }
}
