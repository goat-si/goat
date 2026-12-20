import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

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
}

// MARK: - RS-9 Mobile Wire Board Projector (`wire_project_board_read_result_json` / `wire_project_board_update_json`)

enum MobileWireProjectedBoardUpdate: Sendable, Equatable {
    case event(ThreadBoardPost)
    case member(ThreadBoardMember)
    case receipt(eventID: String, isResolved: Bool)
    case plan(goal: ThreadBoardGoal?, outcomes: [ThreadBoardOutcome])
    case channels([String])
    case summary(ownerThreadID: String?, title: String?, highWater: Int)
    case resync(boardID: String, requiresFullReload: Bool)
}

/// Thin Swift facade over Rust `LANE-RS-9` `wire_project_board_read_result_json` and
/// `wire_project_board_update_json` (`crates/goat2-client-ffi/src/mobile_wire_ffi.rs`).
enum MobileWireBoardProjector {
    static func projectBoardReadResult(
        rawJSON: String,
        threadID: String,
        fallbackTitle: String = "Thread board",
        initialHighWater: Int = 0,
        existingMembers: [ThreadBoardMember] = []
    ) -> (snapshot: ThreadBoardSnapshot, epoch: String?)? {
        let rawOrig = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)
        let untrustedIDs = extractUntrustedEventIDs(from: rawOrig?["events"] as? [[String: Any]])
        #if canImport(GoatClientCore)
        let root: [String: Any]
        if let projectedJSON = try? GoatClientCore.wireProjectBoardReadResultJson(json: rawJSON),
           let parsed = LiveGoatCoreClientProjections.parseJSONObject(projectedJSON) {
            root = parsed
        } else if let rawOrig {
            root = rawOrig
        } else {
            return nil
        }
        #else
        guard let root = rawOrig else { return nil }
        #endif
        let boardID = (root["boardId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !boardID.isEmpty else { return nil }
        let epoch = (root["epoch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let parsedMembers = ((root["members"] as? [[String: Any]]) ?? []).compactMap(decodeMember)
        let members = parsedMembers.isEmpty ? existingMembers : parsedMembers
        let membersByID = Dictionary(uniqueKeysWithValues: members.map { ($0.id, $0) })
        let resolvedIDs = Set(
            ((root["resolvedReceipts"] as? [[String: Any]]) ?? []).compactMap { receipt -> String? in
                guard let id = receipt["eventId"] as? String, !id.isEmpty,
                      ((receipt["state"] as? String)?.lowercased() ?? "resolved") == "resolved" else { return nil }
                return id
            }
        )
        let posts = ((root["events"] as? [[String: Any]]) ?? []).compactMap {
            decodeEvent($0, membersByID: membersByID, resolvedEventIDs: resolvedIDs, untrustedEventIDs: untrustedIDs)
        }
        let hw = max(
            initialHighWater,
            LiveGoatCoreClientProjections.uint64Value(root["highWater"]).map(Int.init) ?? 0,
            posts.map(\.seq).max() ?? 0
        )
        let snapshot = ThreadBoardSnapshot(
            boardID: boardID,
            threadID: threadID,
            title: fallbackTitle,
            members: members,
            posts: posts,
            channels: ["main"],
            isReadOnly: false,
            canResolve: true,
            highWaterSeq: hw
        )
        return (snapshot, (epoch?.isEmpty == false) ? epoch : nil)
    }

    static func projectBoardUpdate(
        rawJSON: String,
        membersByID: [String: ThreadBoardMember] = [:]
    ) -> (boardID: String, update: MobileWireProjectedBoardUpdate)? {
        let rawOrig = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)
        #if canImport(GoatClientCore)
        if let projectedJSON = try? GoatClientCore.wireProjectBoardUpdateJson(json: rawJSON),
           let root = LiveGoatCoreClientProjections.parseJSONObject(projectedJSON) {
            return decodeProjectedUpdateRoot(root, rawFallbackRoot: rawOrig, membersByID: membersByID)
        }
        #endif
        guard let rawOrig else { return nil }
        return decodeProjectedUpdateRoot(rawOrig, rawFallbackRoot: nil, membersByID: membersByID)
    }

    private static func decodeProjectedUpdateRoot(
        _ root: [String: Any],
        rawFallbackRoot: [String: Any]?,
        membersByID: [String: ThreadBoardMember]
    ) -> (boardID: String, update: MobileWireProjectedBoardUpdate)? {
        guard let update = root["update"] as? [String: Any] else { return nil }
        let kind = ((update["updateType"] as? String) ?? (update["type"] as? String) ?? "").lowercased()
        let boardID = (root["boardId"] as? String)
            ?? (update["board_id"] as? String)
            ?? (update["boardId"] as? String)
            ?? ((update["event"] as? [String: Any])?["boardId"] as? String)
            ?? ((update["plan"] as? [String: Any])?["boardId"] as? String)
            ?? ""
        guard !boardID.isEmpty else { return nil }

        switch kind {
        case "event":
            guard let eventObj = update["event"] as? [String: Any] else { return nil }
            let rawEvent = ((rawFallbackRoot?["update"] as? [String: Any])?["event"] as? [String: Any])
            let untrustedIDs = extractUntrustedEventIDs(from: rawEvent.map { [$0] })
            guard let post = decodeEvent(
                eventObj,
                membersByID: membersByID,
                resolvedEventIDs: [],
                untrustedEventIDs: untrustedIDs
            ) else { return nil }
            return (boardID, .event(post))
        case "member":
            guard let membershipObj = update["membership"] as? [String: Any],
                  let member = decodeMember(membershipObj) else { return nil }
            return (boardID, .member(member))
        case "receipt":
            guard let receiptObj = update["receipt"] as? [String: Any],
                  let eventID = receiptObj["eventId"] as? String, !eventID.isEmpty else { return nil }
            return (boardID, .receipt(eventID: eventID, isResolved: (receiptObj["state"] as? String)?.lowercased() == "resolved"))
        case "plan":
            guard let planObj = update["plan"] as? [String: Any] else { return nil }
            let parsed = decodePlan(planObj)
            return (boardID, .plan(goal: parsed.goal, outcomes: parsed.outcomes))
        case "channels":
            let names = ((update["channels"] as? [[String: Any]]) ?? [])
                .compactMap { $0["name"] as? String }
                .filter { !$0.isEmpty }
            guard !names.isEmpty else { return nil }
            return (boardID, .channels(names))
        case "summary":
            let rawSummary = (update["summary"] as? [String: Any])
                ?? ((rawFallbackRoot?["update"] as? [String: Any])?["summary"] as? [String: Any])
            let ownerThread = (rawSummary?["ownerThreadId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            let title = (rawSummary?["title"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            let hw = LiveGoatCoreClientProjections.uint64Value(
                update["high_water"] ?? update["highWater"] ?? rawSummary?["highWater"]
            ).map(Int.init) ?? 0
            return (boardID, .summary(ownerThreadID: ownerThread, title: title, highWater: hw))
        case "resync":
            let requiresReload = (update["requires_full_reload"] as? Bool)
                ?? (update["requiresFullReload"] as? Bool)
                ?? true
            return (boardID, .resync(boardID: boardID, requiresFullReload: requiresReload))
        default:
            return nil
        }
    }

    private static func extractUntrustedEventIDs(from rawEvents: [[String: Any]]?) -> Set<String> {
        Set((rawEvents ?? []).compactMap { ev -> String? in
            guard ((ev["provenance"] as? [String: Any])?["kind"] as? String)?.lowercased() == "untrusted_data",
                  let id = (ev["eventId"] as? String) ?? (ev["id"] as? String), !id.isEmpty else { return nil }
            return id
        })
    }

    static func decodePlan(_ planObj: [String: Any]) -> (goal: ThreadBoardGoal?, outcomes: [ThreadBoardOutcome]) {
        let goal: ThreadBoardGoal?
        if let g = planObj["goal"] as? [String: Any] {
            let title = (g["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let line = ((g["line"] as? String) ?? (g["summary"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            goal = (!title.isEmpty || !line.isEmpty) ? ThreadBoardGoal(title: title, summary: line) : nil
        } else {
            let title = (planObj["goalTitle"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let line = (planObj["goalLine"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            goal = (!title.isEmpty || !line.isEmpty) ? ThreadBoardGoal(title: title, summary: line) : nil
        }
        let outcomes: [ThreadBoardOutcome] = ((planObj["outcomes"] as? [[String: Any]]) ?? []).compactMap { o in
            guard let id = (o["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty,
                  let text = (o["text"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
            return ThreadBoardOutcome(id: id, text: text, status: .waiting, channel: (o["channel"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        return (goal, outcomes)
    }

    static func decodeEvent(
        _ ev: [String: Any],
        membersByID: [String: ThreadBoardMember],
        resolvedEventIDs: Set<String>,
        untrustedEventIDs: Set<String> = []
    ) -> ThreadBoardPost? {
        guard let id = (ev["eventId"] as? String) ?? (ev["id"] as? String), !id.isEmpty else { return nil }
        let rawKind = ((ev["kind"] as? String) ?? "progress").lowercased()
        let kind: ThreadBoardPostKind = switch rawKind {
        case "ask", "question", "decision_ref": .question
        case "emergency", "urgent", "blocked": .urgent
        case "instruction": .instruction
        case "answer": .answer
        case "done": .done
        default: .update
        }
        let seq = LiveGoatCoreClientProjections.uint64Value(ev["seq"]).map(Int.init) ?? (ev["seq"] as? Int) ?? 0
        let authorID: String
        let authorName: String
        var isAuthorDepartedOrDone = false
        if let authorObj = ev["author"] as? [String: Any],
           let principalKind = (authorObj["kind"] as? String)?.lowercased() {
            switch principalKind {
            case "person": (authorID, authorName) = ("person", "You")
            case "system": (authorID, authorName) = ("system", "System")
            case "member":
                let memberID = (authorObj["memberId"] as? String) ?? (authorObj["member_id"] as? String) ?? "member"
                authorID = memberID
                if let member = membersByID[memberID] {
                    authorName = member.displayName
                    isAuthorDepartedOrDone = !member.isActive || member.status == .done || member.status == .departed
                } else {
                    authorName = memberID
                }
            default: (authorID, authorName) = (principalKind, principalKind)
            }
        } else {
            authorID = (ev["authorMemberId"] as? String) ?? (ev["from"] as? String) ?? (rawKind == "system" ? "system" : "agent")
            if let member = membersByID[authorID] {
                authorName = member.displayName
                isAuthorDepartedOrDone = !member.isActive || member.status == .done || member.status == .departed
            } else {
                authorName = (ev["authorAlias"] as? String) ?? (rawKind == "system" ? "System" : authorID)
            }
        }
        let isResolved = (ev["isResolved"] as? Bool) == true || resolvedEventIDs.contains(id) || (ev["resolved"] as? Bool) == true
        let isExternalUntrusted = untrustedEventIDs.contains(id)
            || ((ev["provenance"] as? [String: Any])?["kind"] as? String)?.lowercased() == "untrusted_data"
        return ThreadBoardPost(
            id: id,
            seq: seq,
            authorID: authorID,
            authorName: authorName,
            kind: kind,
            body: (ev["text"] as? String) ?? (ev["body"] as? String) ?? "",
            channel: (ev["channel"] as? String) ?? "main",
            isUrgent: (ev["urgent"] as? Bool) ?? (kind == .urgent),
            isResolved: isResolved,
            isAuthorDepartedOrDone: isAuthorDepartedOrDone,
            isExternalUntrusted: isExternalUntrusted
        )
    }

    static func decodeMember(_ obj: [String: Any]) -> ThreadBoardMember? {
        guard let id = (obj["memberId"] as? String) ?? (obj["id"] as? String), !id.isEmpty else { return nil }
        let alias = (obj["alias"] as? String) ?? id
        let isActive = (obj["active"] as? Bool) ?? ((obj["leftAt"] == nil) || (obj["leftAt"] is NSNull))
        let isMuted = (obj["muted"] as? Bool) ?? false
        let rawStatus = ((obj["status"] as? String) ?? "waiting").lowercased()
        let status: ThreadBoardMemberStatus = !isActive ? .departed : (isMuted ? .muted : (rawStatus == "working" ? .working : (rawStatus == "done" ? .done : (rawStatus == "muted" ? .muted : .waiting))))
        return ThreadBoardMember(
            id: id,
            alias: alias,
            threadTitle: obj["threadTitle"] as? String,
            hostName: obj["hostName"] as? String,
            status: status,
            isActive: isActive,
            lastReadSeq: LiveGoatCoreClientProjections.uint64Value(obj["lastReadSeq"]).map(Int.init) ?? 0
        )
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
        snapshotsByThreadID[threadID] = snapshot.with(posts: snapshot.posts + [post], highWaterSeq: nextSeq)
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
        snapshotsByThreadID[threadID] = snapshot.with(posts: updatedPosts)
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
