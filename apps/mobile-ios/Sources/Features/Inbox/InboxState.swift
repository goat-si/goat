import Foundation

public struct InboxBucketSection: Identifiable, Sendable, Equatable {
    public let bucket: InboxPriorityBucket
    public let items: [InboxDecisionItem]

    public var id: InboxPriorityBucket { bucket }

    public init(bucket: InboxPriorityBucket, items: [InboxDecisionItem]) {
        self.bucket = bucket
        self.items = items
    }
}

public enum InboxFilterSelection: Hashable, Sendable {
    case allBuckets
    case bucket(InboxPriorityBucket)

    public var title: String {
        switch self {
        case .allBuckets:
            return "All"
        case .bucket(let bucket):
            return bucket.rawValue
        }
    }
}

/// Exact RN `InboxTabScreen` view mode switcher (`Grouped` list vs single-item `Focus` triage).
public enum InboxViewMode: String, CaseIterable, Identifiable, Sendable {
    case grouped = "Grouped"
    case focus = "Focus"

    public var id: String { rawValue }
}

/// Exact RN `InboxTabScreen` request-kind filter (`All types`, `Approvals`, `Questions`, `Reviews`, `Updates`).
public enum InboxKindFilter: String, CaseIterable, Identifiable, Sendable {
    case all = "All types"
    case approval = "Approvals"
    case question = "Questions"
    case pullRequestReview = "Reviews"
    case update = "Updates"

    public var id: String { rawValue }

    public func matches(_ kind: InboxDecisionKind) -> Bool {
        switch self {
        case .all:
            return true
        case .approval:
            return kind == .approval
        case .question:
            return kind == .question
        case .pullRequestReview:
            return kind == .pullRequestReview
        case .update:
            return kind == .runningUpdate || kind == .completedResult || kind == .runFailure
        }
    }
}

/// Pure presentation contract for Inbox bucket section headers (`PHIL-02`, `PHIL-03`).
public struct InboxBucketHeaderPresentation: Sendable, Equatable {
    public enum Tone: Sendable, Equatable {
        case attention
        case neutral
    }

    public let showsDot: Bool
    public let tone: Tone

    public init(showsDot: Bool, tone: Tone) {
        self.showsDot = showsDot
        self.tone = tone
    }

    public static func presentation(for bucket: InboxPriorityBucket) -> InboxBucketHeaderPresentation {
        switch bucket {
        case .needsYou:
            return InboxBucketHeaderPresentation(showsDot: true, tone: .attention)
        case .running:
            return InboxBucketHeaderPresentation(showsDot: true, tone: .neutral)
        case .unreadDone:
            return InboxBucketHeaderPresentation(showsDot: false, tone: .neutral)
        case .snoozed:
            return InboxBucketHeaderPresentation(showsDot: false, tone: .neutral)
        }
    }
}

/// Pure presentation contract for Inbox cards (`PHIL-02` Default Is Silent, `PHIL-03` Tactile Monochrome).
public struct InboxItemPresentation: Sendable, Equatable {
    public enum Tone: Sendable, Equatable {
        case attention
        case neutral
    }

    public let symbolName: String?
    public let tone: Tone
    public let showsUnreadDot: Bool
    public let usesSemiboldTitle: Bool

    public init(symbolName: String?, tone: Tone, showsUnreadDot: Bool, usesSemiboldTitle: Bool) {
        self.symbolName = symbolName
        self.tone = tone
        self.showsUnreadDot = showsUnreadDot
        self.usesSemiboldTitle = usesSemiboldTitle
    }

    public static func presentation(for item: InboxDecisionItem) -> InboxItemPresentation {
        let symbolName: String?
        switch item.kind {
        case .approval:
            symbolName = "checkmark.shield"
        case .question:
            symbolName = "questionmark.bubble"
        case .pullRequestReview:
            symbolName = "arrow.triangle.pull"
        case .runFailure:
            symbolName = "exclamationmark.triangle"
        case .runningUpdate:
            symbolName = "bolt.fill"
        case .completedResult:
            symbolName = nil
        }

        let tone: Tone
        switch item.kind {
        case .approval, .question, .pullRequestReview:
            tone = item.bucket == .needsYou ? .attention : .neutral
        case .runFailure, .runningUpdate, .completedResult:
            tone = .neutral
        }

        let showsUnreadDot = item.isUnread && item.kind != .completedResult && item.bucket != .unreadDone
        return InboxItemPresentation(
            symbolName: symbolName,
            tone: tone,
            showsUnreadDot: showsUnreadDot,
            usesSemiboldTitle: item.isUnread
        )
    }
}
