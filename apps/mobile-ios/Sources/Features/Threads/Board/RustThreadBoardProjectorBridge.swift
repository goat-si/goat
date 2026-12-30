import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Scope identity matching Rust `FfiBoardScope` (`crates/goat2-client-ffi/src/board_ffi.rs`).
public struct ThreadBoardProjectorScope: Hashable, Sendable {
    public let accountGeneration: UInt64
    public let environmentID: String
    public let machineID: String
    public let boardID: String
    public let epoch: String

    public init(
        accountGeneration: UInt64 = 1,
        environmentID: String,
        machineID: String,
        boardID: String,
        epoch: String
    ) {
        self.accountGeneration = accountGeneration
        self.environmentID = environmentID
        self.machineID = machineID
        self.boardID = boardID
        self.epoch = epoch
    }
}

/// Thin Swift facade over Rust `BoardProjectorHandle` (`crates/goat2-client-ffi/src/board_ffi.rs`).
/// A build without the core projects no board.
public final class RustThreadBoardProjectorBridge: Sendable {
    #if canImport(GoatClientCore)
    private let handle = BoardProjectorHandle()

    public init() {}

    public func resetSnapshot(
        scope: ThreadBoardProjectorScope, snapshotJSON: String, threadID: String, fallbackTitle: String = "Thread board"
    ) throws -> ThreadBoardSnapshot {
        let patch = try handle.resetSnapshotJson(scope: Self.ffiScope(scope), snapshotJson: snapshotJSON)
        let members = patch.members.map(Self.mapMember)
        let membersByID = Dictionary(members.map { ($0.id, $0) }, uniquingKeysWith: { _, latest in latest })
        let resolvedIDs = Set(patch.receipts.filter { $0.state == .resolved }.map(\.eventId))
        let posts = patch.events
            .sorted { $0.seq != $1.seq ? $0.seq < $1.seq : $0.eventId < $1.eventId }
            .map { Self.mapEvent($0, membersByID: membersByID, resolvedIDs: resolvedIDs) }
        let channels = patch.channels.filter { !$0.archived && !$0.name.isEmpty }.map(\.name)
        return ThreadBoardSnapshot(
            boardID: patch.summary.boardId,
            threadID: threadID,
            title: fallbackTitle,
            goal: patch.summary.goal.map { ThreadBoardGoal(title: $0.title, summary: $0.line) },
            outcomes: patch.outcomes.map(Self.mapOutcome),
            members: members,
            posts: ThreadBoardAttention.linked(posts, members: members),
            channels: channels.isEmpty ? ["main"] : channels,
            isReadOnly: patch.summary.readOnly,
            canResolve: !patch.summary.readOnly,
            highWaterSeq: Int(clamping: patch.summary.highWaterSeq)
        )
    }

    @discardableResult
    public func markRead(scope: ThreadBoardProjectorScope, seq: UInt64) throws -> Bool {
        try handle.markRead(scope: Self.ffiScope(scope), seq: seq)
    }

    @discardableResult
    public func removeScope(scope: ThreadBoardProjectorScope) throws -> Bool {
        try handle.removeScope(scope: Self.ffiScope(scope))
    }

    private static func ffiScope(_ scope: ThreadBoardProjectorScope) -> FfiBoardScope {
        FfiBoardScope(
            accountGeneration: scope.accountGeneration,
            environmentId: scope.environmentID,
            machineId: scope.machineID,
            boardId: scope.boardID,
            epoch: scope.epoch
        )
    }

    private static func mapMember(_ m: FfiBoardMemberRow) -> ThreadBoardMember {
        let status: ThreadBoardMemberStatus
        if !m.active {
            status = .departed
        } else if m.muted {
            status = .muted
        } else {
            switch (m.status ?? "waiting").lowercased() {
            case "working": status = .working
            case "done": status = .done
            case "muted": status = .muted
            default: status = .waiting
            }
        }
        return ThreadBoardMember(
            id: m.memberId, alias: m.origin == .owner ? "" : m.alias ?? "",
            hostName: m.hostName, status: status, isActive: m.active,
            lastReadSeq: Int(clamping: m.lastReadSeq), threadKey: m.threadKey.isEmpty ? nil : m.threadKey
        )
    }

    private static func mapOutcome(_ o: FfiBoardOutcome) -> ThreadBoardOutcome {
        let status: ThreadBoardMemberStatus = switch o.status.lowercased() {
        case "working": .working
        case "done": .done
        case "needs_you", "needsyou", "blocked": .needsYou
        default: .waiting
        }
        return ThreadBoardOutcome(
            id: o.id, text: o.text, status: status, channel: o.channel,
            latestSeq: o.latestSeq.map { Int(clamping: $0) }
        )
    }

    private static func mapEvent(
        _ ev: FfiBoardEventRow,
        membersByID: [String: ThreadBoardMember],
        resolvedIDs: Set<String>
    ) -> ThreadBoardPost {
        let kind: ThreadBoardPostKind = switch ev.kind {
        case .ask, .decisionRef: .question
        case .emergency, .blocked: .urgent
        case .instruction: .instruction
        case .answer: .answer
        case .done: .done
        case .progress, .system, .other: .update
        }
        let authorID: String
        let authorName: String
        var isDeparted = false
        switch ev.author {
        case .person: (authorID, authorName) = ("person", "You")
        case .system: (authorID, authorName) = ("system", "System")
        case .member(let memberId):
            authorID = memberId
            if let m = membersByID[memberId] {
                authorName = m.displayName
                isDeparted = !m.isActive || m.status == .departed
            } else {
                authorName = ThreadBoardFormatting.shortBoardID(memberId)
            }
        }
        return ThreadBoardPost(
            id: ev.eventId, seq: Int(clamping: ev.seq), authorID: authorID, authorName: authorName,
            kind: kind, body: ev.text, channel: ev.channel ?? "main",
            isUrgent: ev.urgent || kind == .urgent,
            isResolved: resolvedIDs.contains(ev.eventId),
            isAuthorDepartedOrDone: isDeparted,
            isExternalUntrusted: ev.untrustedSource != nil,
            createdAt: LiveThreadRuntimeStore.parseRFC3339(ev.createdAt),
            replyToEventID: ev.replyTo,
            rootEventID: ev.rootEventId.isEmpty || ev.rootEventId == ev.eventId ? nil : ev.rootEventId,
            isEmergency: ev.kind == .emergency
        )
    }
    #else
    private static let unavailable = GoatCoreError.rpcFailure(message: "Boards need the Rust core.")

    public init() {}

    public func resetSnapshot(
        scope: ThreadBoardProjectorScope, snapshotJSON: String, threadID: String, fallbackTitle: String = "Thread board"
    ) throws -> ThreadBoardSnapshot { throw Self.unavailable }

    @discardableResult
    public func markRead(scope: ThreadBoardProjectorScope, seq: UInt64) throws -> Bool { throw Self.unavailable }

    @discardableResult
    public func removeScope(scope: ThreadBoardProjectorScope) throws -> Bool { throw Self.unavailable }
    #endif
}
