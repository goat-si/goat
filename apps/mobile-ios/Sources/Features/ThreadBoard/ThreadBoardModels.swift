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

    public var displayLabel: String {
        switch self {
        case .working: return "Working"
        case .waiting: return "Waiting"
        case .needsYou: return "Needs you"
        case .done: return "Done"
        case .muted: return "Muted"
        case .departed: return "Left the board"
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
    public let alias: String
    public let threadTitle: String?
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
        lastReadSeq: Int = 0
    ) {
        self.id = id
        self.alias = alias
        self.threadTitle = threadTitle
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
        return ThreadBoardFormatting.shortBoardID(id)
    }
}

/// A single message or escalation posted to the shared Thread Board.
public struct ThreadBoardPost: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let seq: Int
    public let authorID: String
    public let authorName: String
    public let kind: ThreadBoardPostKind
    public let body: String
    public let channel: String
    public let timestampLabel: String
    public let isUrgent: Bool
    public let isResolved: Bool
    public let isAuthorDepartedOrDone: Bool
    public let replyToSeq: Int?
    public let isExternalUntrusted: Bool

    public init(
        id: String,
        seq: Int,
        authorID: String,
        authorName: String,
        kind: ThreadBoardPostKind,
        body: String,
        channel: String = "main",
        timestampLabel: String = "Just now",
        isUrgent: Bool = false,
        isResolved: Bool = false,
        isAuthorDepartedOrDone: Bool = false,
        replyToSeq: Int? = nil,
        isExternalUntrusted: Bool = false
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
    }

    /// True if this post requires human attention and has not yet been resolved.
    public var needsAttention: Bool {
        !isResolved && (isUrgent || kind == .urgent || kind == .question)
    }

    /// Mirrors RN `mobileAttention`: non-urgent questions whose author departed or finished
    /// fold into stale attention; urgent/emergency escalations are never downgraded to stale.
    public var isStaleAttention: Bool {
        needsAttention && !isUrgent && kind != .urgent && isAuthorDepartedOrDone
    }

    public func resolving() -> ThreadBoardPost {
        ThreadBoardPost(
            id: id,
            seq: seq,
            authorID: authorID,
            authorName: authorName,
            kind: kind,
            body: body,
            channel: channel,
            timestampLabel: timestampLabel,
            isUrgent: isUrgent,
            isResolved: true,
            isAuthorDepartedOrDone: isAuthorDepartedOrDone,
            replyToSeq: replyToSeq,
            isExternalUntrusted: isExternalUntrusted
        )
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
}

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
            return "Board is unavailable."
        case .readOnly:
            return "This board is read-only."
        case .forbidden:
            return "Update GOAT on the machine that owns this board to clear items from here."
        case .postNotFound:
            return "This update is unavailable."
        case .emptyMessage:
            return "Enter a message before posting to the board."
        case .transport(let message):
            return message.isEmpty ? "Could not reach the board. Try again." : message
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
/// Throws `ThreadBoardError.boardUnavailable` for unknown thread IDs unless `allowGeneratedFallback`
/// is explicitly enabled for Xcode previews.
public actor PreviewThreadBoardService: ThreadBoardServiceProtocol {
    private var snapshotsByThreadID: [String: ThreadBoardSnapshot]
    private var requestLogByClientID: [String: ThreadBoardPost] = [:]
    private var readSeqByBoardID: [String: Int] = [:]
    private var subscribersByBoardID: [String: [UUID: AsyncStream<ThreadBoardLiveUpdate>.Continuation]] = [:]
    private let allowGeneratedFallback: Bool

    public init(
        snapshots: [ThreadBoardSnapshot] = [PreviewThreadBoardService.sampleSnapshot()],
        allowGeneratedFallback: Bool = false
    ) {
        var map: [String: ThreadBoardSnapshot] = [:]
        for snapshot in snapshots {
            map[snapshot.threadID] = snapshot
        }
        self.snapshotsByThreadID = map
        self.allowGeneratedFallback = allowGeneratedFallback
    }

    public func lastReadSeq(for boardID: String) -> Int {
        readSeqByBoardID[boardID] ?? 0
    }

    public func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot {
        if let existing = snapshotsByThreadID[threadID] {
            return existing
        }
        guard allowGeneratedFallback else {
            throw ThreadBoardError.boardUnavailable
        }
        let generated = PreviewThreadBoardService.sampleSnapshot(threadID: threadID)
        snapshotsByThreadID[threadID] = generated
        return generated
    }

    public func postMessage(
        boardID: String,
        draft: ThreadBoardPostDraft,
        clientRequestID: String
    ) async throws -> ThreadBoardPost {
        let trimmed = draft.body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw ThreadBoardError.emptyMessage
        }
        if let existing = requestLogByClientID[clientRequestID] {
            return existing
        }
        guard let (threadID, snapshot) = snapshotsByThreadID.first(where: { $0.value.boardID == boardID }) else {
            throw ThreadBoardError.boardUnavailable
        }
        guard !snapshot.isReadOnly else {
            throw ThreadBoardError.readOnly
        }
        let nextSeq = max(snapshot.highWaterSeq, snapshot.posts.map(\.seq).max() ?? 0) + 1
        let post = ThreadBoardPost(
            id: "evt_\(nextSeq)_\(clientRequestID.prefix(6))",
            seq: nextSeq,
            authorID: "owner",
            authorName: "@owner",
            kind: draft.isUrgent ? .urgent : draft.kind,
            body: trimmed,
            channel: draft.channel,
            timestampLabel: "Just now",
            isUrgent: draft.isUrgent,
            isResolved: false,
            replyToSeq: draft.replyToSeq
        )
        requestLogByClientID[clientRequestID] = post
        snapshotsByThreadID[threadID] = ThreadBoardSnapshot(
            boardID: snapshot.boardID,
            threadID: snapshot.threadID,
            title: snapshot.title,
            goal: snapshot.goal,
            outcomes: snapshot.outcomes,
            members: snapshot.members,
            posts: snapshot.posts + [post],
            channels: snapshot.channels,
            isReadOnly: snapshot.isReadOnly,
            canResolve: snapshot.canResolve,
            highWaterSeq: nextSeq
        )
        broadcast(.postUpserted(post), to: boardID)
        return post
    }

    public func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost {
        guard let (threadID, snapshot) = snapshotsByThreadID.first(where: { $0.value.boardID == boardID }) else {
            throw ThreadBoardError.boardUnavailable
        }
        guard !snapshot.isReadOnly, snapshot.canResolve else {
            throw ThreadBoardError.forbidden
        }
        guard let index = snapshot.posts.firstIndex(where: { $0.id == postID }) else {
            throw ThreadBoardError.postNotFound
        }
        var updatedPosts = snapshot.posts
        let resolved = updatedPosts[index].resolving()
        updatedPosts[index] = resolved
        snapshotsByThreadID[threadID] = ThreadBoardSnapshot(
            boardID: snapshot.boardID,
            threadID: snapshot.threadID,
            title: snapshot.title,
            goal: snapshot.goal,
            outcomes: snapshot.outcomes,
            members: snapshot.members,
            posts: updatedPosts,
            channels: snapshot.channels,
            isReadOnly: snapshot.isReadOnly,
            canResolve: snapshot.canResolve,
            highWaterSeq: snapshot.highWaterSeq
        )
        broadcast(.postUpserted(resolved), to: boardID)
        return resolved
    }

    public func markRead(boardID: String, seq: Int) async throws {
        guard snapshotsByThreadID.values.contains(where: { $0.boardID == boardID }) else {
            throw ThreadBoardError.boardUnavailable
        }
        let next = max(readSeqByBoardID[boardID] ?? 0, seq)
        readSeqByBoardID[boardID] = next
        broadcast(.readReceipt(seq: next), to: boardID)
    }

    public func subscribeUpdates(boardID: String) async -> AsyncStream<ThreadBoardLiveUpdate> {
        let token = UUID()
        return AsyncStream { continuation in
            var map = subscribersByBoardID[boardID] ?? [:]
            map[token] = continuation
            subscribersByBoardID[boardID] = map
            continuation.onTermination = { [weak self] _ in
                Task { await self?.removeSubscriber(token: token, boardID: boardID) }
            }
        }
    }

    private func removeSubscriber(token: UUID, boardID: String) {
        subscribersByBoardID[boardID]?.removeValue(forKey: token)
    }

    private func broadcast(_ update: ThreadBoardLiveUpdate, to boardID: String) {
        guard let listeners = subscribersByBoardID[boardID] else { return }
        for continuation in listeners.values {
            continuation.yield(update)
        }
    }

    public static func sampleSnapshot(threadID: String = "thr_wave11c_ios") -> ThreadBoardSnapshot {
        ThreadBoardSnapshot(
            boardID: "brd_\(threadID)",
            threadID: threadID,
            title: "Wave 11C Release Board",
            goal: ThreadBoardGoal(
                title: "Ship iOS Voice, Find, and Thread Board",
                summary: "Verify Swift 6 strict concurrency, Recessed Precision contrast, and stacked PR readiness."
            ),
            outcomes: [
                ThreadBoardOutcome(
                    id: "out_voice",
                    text: "Monochrome voice input bar with AVFoundation guard",
                    status: .done,
                    channel: "ios",
                    latestSeq: 12
                ),
                ThreadBoardOutcome(
                    id: "out_find",
                    text: "Unicode and Hangul in-thread conversation search",
                    status: .working,
                    channel: "ios",
                    latestSeq: 14
                ),
                ThreadBoardOutcome(
                    id: "out_board",
                    text: "Multi-agent escalations and stale-load guard",
                    status: .needsYou,
                    channel: "main",
                    latestSeq: 15
                ),
            ],
            members: [
                ThreadBoardMember(
                    id: "bmb_ios_lane",
                    alias: "ios-lane",
                    threadTitle: "iOS Native Lane",
                    hostName: "mac-studio",
                    status: .working,
                    isActive: true,
                    lastReadSeq: 15
                ),
                ThreadBoardMember(
                    id: "bmb_qa_gate",
                    alias: "qa-gate",
                    threadTitle: "Xcode Gate",
                    hostName: "mbp-hub",
                    status: .needsYou,
                    isActive: true,
                    lastReadSeq: 14
                ),
                ThreadBoardMember(
                    id: "bmb_design",
                    alias: "design-audit",
                    threadTitle: "Design Audit",
                    hostName: "mac-studio",
                    status: .done,
                    isActive: true,
                    lastReadSeq: 15
                ),
            ],
            posts: [
                ThreadBoardPost(
                    id: "evt_12",
                    seq: 12,
                    authorID: "bmb_ios_lane",
                    authorName: "iOS Native Lane",
                    kind: .update,
                    body: "Voice metering normalization matches RN -60 dB noise floor and 64-sample rolling buffer.",
                    channel: "ios",
                    timestampLabel: "8m ago",
                    isUrgent: false,
                    isResolved: false
                ),
                ThreadBoardPost(
                    id: "evt_14",
                    seq: 14,
                    authorID: "bmb_qa_gate",
                    authorName: "Xcode Gate",
                    kind: .urgent,
                    body: "Confirm microphone permission denied recovery routes directly to iOS Settings before TestFlight cut.",
                    channel: "main",
                    timestampLabel: "3m ago",
                    isUrgent: true,
                    isResolved: false
                ),
                ThreadBoardPost(
                    id: "evt_15",
                    seq: 15,
                    authorID: "bmb_design",
                    authorName: "Design Audit",
                    kind: .question,
                    body: "Should resolved urgent escalations remain visible under the Resolved filter chip?",
                    channel: "main",
                    timestampLabel: "1m ago",
                    isUrgent: false,
                    isResolved: false,
                    replyToSeq: 14
                ),
                ThreadBoardPost(
                    id: "evt_11",
                    seq: 11,
                    authorID: "bmb_design",
                    authorName: "Design Audit",
                    kind: .done,
                    body: "Verified 2x Light and Dark contrast tokens against Recessed Precision palette.",
                    channel: "main",
                    timestampLabel: "14m ago",
                    isUrgent: false,
                    isResolved: true
                ),
            ],
            channels: ["main", "ios"],
            isReadOnly: false,
            canResolve: true,
            highWaterSeq: 15
        )
    }
}
