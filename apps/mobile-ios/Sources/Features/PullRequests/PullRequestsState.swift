import Foundation

public enum PullRequestsLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(PrSnapshot)
    case failed(String)
}

public enum PullRequestDetailLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(PrDetailItem)
    case failed(String)
}

public enum PrActionMessageTone: Sendable, Equatable {
    case neutral
    case success
    case warning
    case error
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

public enum PrStateFilterOption: String, CaseIterable, Identifiable, Sendable, Equatable {
    case all = "All"
    case open = "Open"
    case draft = "Draft"
    case merged = "Merged"
    case closed = "Closed"

    public var id: String { rawValue }

    public var prState: PrState? {
        switch self {
        case .all: return nil
        case .open: return .open
        case .draft: return .draft
        case .merged: return .merged
        case .closed: return .closed
        }
    }
}

public enum PendingPrConfirmation: Identifiable, Sendable, Equatable {
    case merge(prID: String, number: UInt64, headSHA: String, method: PrMergeMethod)
    case approve(prID: String, number: UInt64, headSHA: String)
    case requestChanges(prID: String, number: UInt64, headSHA: String, body: String)
    case close(prID: String, number: UInt64, headSHA: String)
    case reopen(prID: String, number: UInt64, headSHA: String)

    public var id: String {
        switch self {
        case .merge(let id, _, _, let method): return "merge-\(id)-\(method.rawValue)"
        case .approve(let id, _, _): return "approve-\(id)"
        case .requestChanges(let id, _, _, _): return "changes-\(id)"
        case .close(let id, _, _): return "close-\(id)"
        case .reopen(let id, _, _): return "reopen-\(id)"
        }
    }

    public var title: String {
        switch self {
        case .merge(_, let number, _, let method): return "\(method.rawValue) merge PR #\(number)?"
        case .approve(_, let number, _): return "Approve PR #\(number)?"
        case .requestChanges(_, let number, _, _): return "Request changes on PR #\(number)?"
        case .close(_, let number, _): return "Close PR #\(number)?"
        case .reopen(_, let number, _): return "Reopen PR #\(number)?"
        }
    }

    public var confirmButtonTitle: String {
        switch self {
        case .merge(_, _, _, let method): return "Confirm \(method.rawValue) Merge"
        case .approve: return "Confirm Approve"
        case .requestChanges: return "Submit Changes Requested"
        case .close: return "Confirm Close"
        case .reopen: return "Confirm Reopen"
        }
    }

    public var isDestructive: Bool {
        switch self {
        case .close, .requestChanges: return true
        case .merge, .approve, .reopen: return false
        }
    }

    public var shortSHA: String {
        switch self {
        case .merge(_, _, let sha, _), .approve(_, _, let sha), .requestChanges(_, _, let sha, _),
             .close(_, _, let sha), .reopen(_, _, let sha):
            return String(sha.prefix(7))
        }
    }
}
