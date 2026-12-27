import Foundation

/// Classification of a multi-agent board event, aligned with `apps/mobile/src/features/board/`.
public enum ThreadBoardPostKind: String, Sendable, Equatable, Codable, CaseIterable {
    case update
    case question
    case urgent
    case instruction
    case answer
    case done

    public var displayLabel: String {
        switch self {
        case .update: return "Update"
        case .question: return "Needs you"
        case .urgent: return "Urgent"
        case .instruction: return "Instruction"
        case .answer: return "Answer"
        case .done: return "Done"
        }
    }

    public var sfSymbol: String {
        switch self {
        case .update: return "text.bubble"
        case .question: return "questionmark.circle"
        case .urgent: return "exclamationmark.circle"
        case .instruction: return "arrow.turn.down.right"
        case .answer: return "checkmark.bubble"
        case .done: return "checkmark.circle"
        }
    }
}

/// Live activity status for a member participating in a Thread Board.
public enum ThreadBoardMemberStatus: String, Sendable, Equatable, Codable {
    case working
    case waiting
    case needsYou
    case done
    case muted
    case departed

    public var displayLabel: String { displayLabel(locale: GoatL10n.activeLocale) }

    public func displayLabel(locale: Locale) -> String {
        switch self {
        case .working: return GoatL10n.sourceText("Working", locale: locale)
        case .waiting: return GoatL10n.sourceText("Waiting", locale: locale)
        case .needsYou: return GoatL10n.sourceText("Needs you", locale: locale)
        case .done: return GoatL10n.sourceText("Done", locale: locale)
        case .muted: return GoatL10n.sourceTextInContext("board", "Muted", locale: locale)
        case .departed: return GoatL10n.sourceText("Left the board", locale: locale)
        }
    }
}

/// Filter tabs for scanning board posts (`PHIL-05`: one filter chip grammar per surface).
public enum ThreadBoardFilter: String, Sendable, Equatable, CaseIterable, Identifiable {
    case all = "All"
    case urgent = "Urgent"
    case unresolved = "Needs you"
    case resolved = "Resolved"

    public var id: String { rawValue }

    public func title(locale: Locale) -> String {
        switch self {
        case .all: return GoatL10n.sourceText("All", locale: locale)
        case .urgent: return GoatL10n.sourceText("Urgent", locale: locale)
        case .unresolved: return GoatL10n.sourceText("Needs you", locale: locale)
        case .resolved: return GoatL10n.sourceText("Resolved", locale: locale)
        }
    }
}

/// Shared board goal displayed above outcomes (`PHIL-07` data before lists).
public struct ThreadBoardGoal: Sendable, Equatable, Hashable {
    public let title: String
    public let summary: String

    public init(title: String, summary: String) {
        self.title = title
        self.summary = summary
    }
}

/// Outcome tracked on a multi-agent board.
public struct ThreadBoardOutcome: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let text: String
    public let status: ThreadBoardMemberStatus
    public let channel: String?
    public let latestSeq: Int?

    public init(
        id: String,
        text: String,
        status: ThreadBoardMemberStatus = .waiting,
        channel: String? = nil,
        latestSeq: Int? = nil
    ) {
        self.id = id
        self.text = text
        self.status = status
        self.channel = channel
        self.latestSeq = latestSeq
    }
}

/// Active or departed agent member on the board.
public struct ThreadBoardMember: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    /// The member's name on the board, empty when it has none.
    public let alias: String
    public let threadTitle: String?
    /// The thread the member is.
    public let threadKey: String?
    public let hostName: String?
    public let status: ThreadBoardMemberStatus
    public let isActive: Bool
    public let lastReadSeq: Int

    public init(
        id: String,
        alias: String,
        threadTitle: String? = nil,
        hostName: String? = nil,
        status: ThreadBoardMemberStatus = .waiting,
        isActive: Bool = true,
        lastReadSeq: Int = 0,
        threadKey: String? = nil
    ) {
        self.id = id
        self.alias = alias
        self.threadTitle = threadTitle
        self.threadKey = threadKey
        self.hostName = hostName
        self.status = status
        self.isActive = isActive
        self.lastReadSeq = lastReadSeq
    }

    /// Mirrors RN `memberLabel`: thread title, then `@alias`, then shortened ID.
    public var displayName: String {
        if let threadTitle, !threadTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return threadTitle
        }
        let cleanedAlias = alias.trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "@"))
        if !cleanedAlias.isEmpty {
            return "@\(cleanedAlias)"
        }
        return ThreadBoardFormatting.shortBoardID(threadKey.map(HostScopedThreadID.rawThreadID(from:)) ?? id)
    }

    /// The same member under another thread title.
    func titled(_ title: String?) -> ThreadBoardMember {
        ThreadBoardMember(
            id: id, alias: alias, threadTitle: title, hostName: hostName, status: status, isActive: isActive,
            lastReadSeq: lastReadSeq, threadKey: threadKey
        )
    }
}

/// A single message or escalation posted to the shared Thread Board.
public struct ThreadBoardPost: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let seq: Int
    public let authorID: String
    public internal(set) var authorName: String
    public let kind: ThreadBoardPostKind
    public let body: String
    public let channel: String
    public let timestampLabel: String
    public let isUrgent: Bool
    public internal(set) var isResolved: Bool
    /// The author left the board, or reported done after this post.
    public internal(set) var isAuthorDepartedOrDone: Bool
    public internal(set) var replyToSeq: Int?
    public let isExternalUntrusted: Bool
    /// When the board recorded the post.
    public let createdAt: Date?
    public let replyToEventID: String?
    /// First post of the conversation. Nil when the post starts one.
    public let rootEventID: String?
    /// An emergency waits for the person even after its author left.
    public let isEmergency: Bool
    /// Another open post of the same conversation still has its author.
    public internal(set) var isConversationLive = false

    public init(
        id: String,
        seq: Int,
        authorID: String,
        authorName: String,
        kind: ThreadBoardPostKind,
        body: String,
        channel: String = "main",
        timestampLabel: String = "",
        isUrgent: Bool = false,
        isResolved: Bool = false,
        isAuthorDepartedOrDone: Bool = false,
        replyToSeq: Int? = nil,
        isExternalUntrusted: Bool = false,
        createdAt: Date? = nil,
        replyToEventID: String? = nil,
        rootEventID: String? = nil,
        isEmergency: Bool? = nil
    ) {
        self.id = id
        self.seq = seq
        self.authorID = authorID
        self.authorName = authorName
        self.kind = kind
        self.body = body
        self.channel = channel.isEmpty ? "main" : channel
        self.timestampLabel = timestampLabel
        self.isUrgent = isUrgent || kind == .urgent
        self.isResolved = isResolved
        self.isAuthorDepartedOrDone = isAuthorDepartedOrDone
        self.replyToSeq = replyToSeq
        self.isExternalUntrusted = isExternalUntrusted
        self.createdAt = createdAt
        self.replyToEventID = replyToEventID
        self.rootEventID = rootEventID
        // Blocked and emergency posts are both urgent. When the source did not say which, it counts as an emergency.
        self.isEmergency = isEmergency ?? (isUrgent || kind == .urgent)
    }

    /// True if this post requires human attention and has not yet been resolved.
    public var needsAttention: Bool {
        !isResolved && (isUrgent || kind == .urgent || kind == .question)
    }

    /// RN `mobileAttention`: an open conversation whose authors all left or finished. An emergency never becomes stale.
    /// The badge, the filters, the row label and Clear all share this one rule (ThreadBoardAttention keeps its inputs).
    public var isStaleAttention: Bool {
        needsAttention && !isEmergency && isAuthorDepartedOrDone && !isConversationLive
    }

    public func resolving() -> ThreadBoardPost {
        var resolved = self
        resolved.isResolved = true
        return resolved
    }
}

/// Complete snapshot of a Thread Board at a point in time.
public struct ThreadBoardSnapshot: Sendable, Equatable {
    public let boardID: String
    public let threadID: String
    public let title: String
    public let goal: ThreadBoardGoal?
    public let outcomes: [ThreadBoardOutcome]
    public let members: [ThreadBoardMember]
    public let posts: [ThreadBoardPost]
    public let channels: [String]
    public let isReadOnly: Bool
    public let canResolve: Bool
    public let highWaterSeq: Int

    public init(
        boardID: String,
        threadID: String,
        title: String,
        goal: ThreadBoardGoal? = nil,
        outcomes: [ThreadBoardOutcome] = [],
        members: [ThreadBoardMember] = [],
        posts: [ThreadBoardPost] = [],
        channels: [String] = ["main"],
        isReadOnly: Bool = false,
        canResolve: Bool = true,
        highWaterSeq: Int? = nil
    ) {
        self.boardID = boardID
        self.threadID = threadID
        self.title = title
        self.goal = goal
        self.outcomes = outcomes
        self.members = members
        self.posts = posts
        self.channels = channels.isEmpty ? ["main"] : channels
        self.isReadOnly = isReadOnly
        self.canResolve = canResolve
        self.highWaterSeq = highWaterSeq ?? (posts.map(\.seq).max() ?? 0)
    }

    public func with(
        title: String? = nil,
        goal: ThreadBoardGoal?? = nil,
        outcomes: [ThreadBoardOutcome]? = nil,
        members: [ThreadBoardMember]? = nil,
        posts: [ThreadBoardPost]? = nil,
        channels: [String]? = nil,
        highWaterSeq: Int? = nil
    ) -> ThreadBoardSnapshot {
        ThreadBoardSnapshot(
            boardID: boardID,
            threadID: threadID,
            title: title ?? self.title,
            goal: goal ?? self.goal,
            outcomes: outcomes ?? self.outcomes,
            members: members ?? self.members,
            posts: posts ?? self.posts,
            channels: channels ?? self.channels,
            isReadOnly: isReadOnly,
            canResolve: canResolve,
            highWaterSeq: highWaterSeq ?? self.highWaterSeq
        )
    }

    /// Members and their posts under the titles of their threads, by raw thread id. The host sends no titles.
    func named(_ titles: [String: String]) -> ThreadBoardSnapshot {
        guard !titles.isEmpty else { return self }
        var names: [String: String] = [:]
        let members = members.map { member in
            guard let key = member.threadKey, let title = titles[HostScopedThreadID.rawThreadID(from: key)],
                  title != member.threadTitle else { return member }
            names[member.id] = title
            return member.titled(title)
        }
        guard !names.isEmpty else { return self }
        return with(members: members, posts: posts.map { post in
            guard let name = names[post.authorID] else { return post }
            var post = post
            post.authorName = name
            return post
        })
    }
}

// MARK: - RS-9 Mobile Wire Board Projector (`wire_project_board_read_result_json` / `wire_project_board_update_json`)

/// Real-time update delivered from a host board subscription (`useMobileBoard.ts`).
public enum ThreadBoardLiveUpdate: Sendable, Equatable {
    case postUpserted(ThreadBoardPost)
    case snapshotReplaced(ThreadBoardSnapshot)
    case readReceipt(seq: Int)
}

/// Load lifecycle state for `ThreadBoardViewModel`.
public enum ThreadBoardLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(ThreadBoardSnapshot)
    case failed(String)
}

/// Draft payload for posting a message or urgent escalation to the board.
public struct ThreadBoardPostDraft: Sendable, Equatable {
    public var body: String
    public var kind: ThreadBoardPostKind
    public var targetMemberID: String?
    public var channel: String
    public var isUrgent: Bool
    public var replyToSeq: Int?

    public init(
        body: String = "",
        kind: ThreadBoardPostKind = .instruction,
        targetMemberID: String? = nil,
        channel: String = "main",
        isUrgent: Bool = false,
        replyToSeq: Int? = nil
    ) {
        self.body = body
        self.kind = kind
        self.targetMemberID = targetMemberID
        self.channel = channel.isEmpty ? "main" : channel
        self.isUrgent = isUrgent
        self.replyToSeq = replyToSeq
    }
}

/// Typed idempotency payload key covering every mutable field including `replyToSeq`.
public struct ThreadBoardPostAttemptKey: Sendable, Equatable, Hashable {
    public let boardID: String
    public let kind: ThreadBoardPostKind
    public let channel: String
    public let targetMemberID: String?
    public let isUrgent: Bool
    public let replyToSeq: Int?
    public let body: String

    public init(boardID: String, draft: ThreadBoardPostDraft) {
        self.boardID = boardID
        self.kind = draft.kind
        self.channel = draft.channel
        self.targetMemberID = draft.targetMemberID
        self.isUrgent = draft.isUrgent
        self.replyToSeq = draft.replyToSeq
        self.body = draft.body
    }
}

/// Domain errors thrown by a `ThreadBoardServiceProtocol` implementation.
public enum ThreadBoardError: Error, LocalizedError, Sendable, Equatable {
    case boardUnavailable
    case readOnly
    case forbidden
    case postNotFound
    case emptyMessage
    case transport(String)

    public var errorDescription: String? {
        switch self {
        case .boardUnavailable:
            return GoatL10n.sourceText("Board is unavailable.")
        case .readOnly:
            return GoatL10n.sourceText("This board is read-only.")
        case .forbidden:
            return GoatL10n.sourceText("Update GOAT on the machine that owns this board to clear items from here.")
        case .postNotFound:
            return GoatL10n.sourceText("This update is unavailable.")
        case .emptyMessage:
            return GoatL10n.sourceText("Enter a message before posting to the board.")
        case .transport(let message):
            return message.isEmpty ? GoatL10n.sourceText("Could not reach the board. Try again.") : message
        }
    }
}

/// Pure formatting helpers matching RN `boardPresentation.ts`.
public enum ThreadBoardFormatting {
    public static func seqLabel(_ seq: Int) -> String {
        "#\(seq)"
    }

    public static func shortBoardID(_ raw: String) -> String {
        let lower = raw.lowercased()
        let hasKnownPrefix = lower.hasPrefix("thr_") || lower.hasPrefix("bmb_")
        guard hasKnownPrefix, raw.count >= 16 else { return raw }
        return "\(raw.prefix(8))…\(raw.suffix(4))"
    }
}

/// Transport contract for loading, subscribing, marking read, posting to, and resolving items on a Thread Board.
public protocol ThreadBoardServiceProtocol: Sendable {
    func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot
    func postMessage(
        boardID: String,
        draft: ThreadBoardPostDraft,
        clientRequestID: String
    ) async throws -> ThreadBoardPost
    func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost
    func markRead(boardID: String, seq: Int) async throws
    func subscribeUpdates(boardID: String) async -> AsyncStream<ThreadBoardLiveUpdate>
}

public extension ThreadBoardServiceProtocol {
    func markRead(boardID: String, seq: Int) async throws {
        _ = boardID
        _ = seq
    }

    func subscribeUpdates(boardID: String) async -> AsyncStream<ThreadBoardLiveUpdate> {
        _ = boardID
        return AsyncStream { continuation in
            continuation.finish()
        }
    }
}

/// Deterministic actor-backed preview & test service seeded with explicit board snapshots.
///
