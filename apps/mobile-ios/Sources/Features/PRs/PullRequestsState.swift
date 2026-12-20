import Foundation

public enum PullRequestsListLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded
    case failed(String)
}

public extension PrCheckConclusion {
    /// Clean human-readable label for CI check conclusions (never raw camelCase strings like `Timedout`).
    var displayLabel: String {
        switch self {
        case .success: return "Passed"
        case .failure: return "Failed"
        case .neutral: return "Neutral"
        case .cancelled: return "Cancelled"
        case .timedOut: return "Timed out"
        case .skipped: return "Skipped"
        case .actionRequired: return "Action required"
        case .pending: return "Pending"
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

    public var title: String {
        switch self {
        case .error:
            return "Couldn't load pull requests"
        case .connectEnvironment:
            return "Connect an environment"
        case .environmentOffline:
            return "Environment offline"
        case .unavailableForProject:
            return "Pull requests are unavailable for this project."
        case .noRepositories:
            return "No repositories found"
        case .noSearchResults:
            return "No results"
        case .noMatchingPullRequests:
            return "No matching pull requests"
        }
    }

    public var detail: String {
        switch self {
        case .error(let message):
            return message
        case .connectEnvironment:
            return "Add an environment in Settings to browse its pull requests."
        case .environmentOffline:
            return "Reconnect to load pull requests that aren't saved on this device."
        case .unavailableForProject:
            return "No supported Git remote found for this project."
        case .noRepositories:
            return "None of the selected environments' projects have a supported Git repository."
        case .noSearchResults, .noMatchingPullRequests:
            return "Pull requests from the selected environments' projects appear here."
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
            return "Mark ready for review"
        case .draft:
            return "Convert to draft"
        default:
            return "Update"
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
            return "Enter a name for this view."
        case .tooLong:
            return "Use 80 characters or fewer."
        case .duplicate:
            return "A view with this name already exists."
        }
    }
}

public enum PullRequestListFormatting {
    public static func openLabel(for entry: PullRequestListEntry) -> String {
        entry.changeRequestSingular.lowercased() == "merge request"
            ? "Open merge request"
            : "Open pull request"
    }

    public static func closeLabel(for entry: PullRequestListEntry) -> String {
        entry.changeRequestSingular.lowercased() == "merge request"
            ? "Close merge request"
            : "Close pull request"
    }

    public static func reopenLabel(for entry: PullRequestListEntry) -> String {
        entry.changeRequestSingular.lowercased() == "merge request"
            ? "Reopen merge request"
            : "Reopen pull request"
    }

    public static func openOnProviderLabel(for entry: PullRequestListEntry) -> String {
        let trimmed = entry.providerName.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "Open in browser" : "Open on \(trimmed)"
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
