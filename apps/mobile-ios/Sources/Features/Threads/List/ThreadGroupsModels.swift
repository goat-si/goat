import Foundation

/// Role of a member inside a Phase 3A manual/batch thread group (`crates/goat2-contracts/src/thread_group.rs:53-59`).
public enum ThreadGroupMemberRole: String, Sendable, Equatable, Hashable {
    case parent
    case child
    case member
    case unknown

    public init(wireValue: String) {
        self = ThreadGroupMemberRole(rawValue: wireValue.lowercased()) ?? .unknown
    }
}

public struct ThreadGroupMemberRecord: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { "\(machineID)::\(threadID)" }
    public let machineID: String
    public let threadID: String
    public let role: ThreadGroupMemberRole
    public let rawRole: String

    public init(machineID: String, threadID: String, role: ThreadGroupMemberRole = .member, rawRole: String? = nil) {
        self.machineID = machineID
        self.threadID = threadID
        self.role = role
        self.rawRole = rawRole ?? role.rawValue
    }
}

public struct ThreadGroupMemberInputRecord: Sendable, Equatable, Hashable {
    public let machineID: String?
    public let threadID: String
    public let role: ThreadGroupMemberRole?

    public init(machineID: String? = nil, threadID: String, role: ThreadGroupMemberRole? = nil) {
        self.machineID = machineID
        self.threadID = threadID
        self.role = role
    }

    func toWireObject() -> [String: Any] {
        var obj: [String: Any] = ["threadId": threadID]
        if let machineID = machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !machineID.isEmpty {
            obj["machineId"] = machineID
        }
        if let role, role != .unknown {
            obj["role"] = role.rawValue
        }
        return obj
    }
}

public struct ThreadGroupMemberRefRecord: Sendable, Equatable, Hashable {
    public let machineID: String?
    public let threadID: String

    public init(machineID: String? = nil, threadID: String) {
        self.machineID = machineID
        self.threadID = threadID
    }

    func toWireObject() -> [String: Any] {
        var obj: [String: Any] = ["threadId": threadID]
        if let machineID = machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !machineID.isEmpty {
            obj["machineId"] = machineID
        }
        return obj
    }
}

/// Canonical Phase 3A ThreadGroup record (`crates/goat2-contracts/src/thread_group.rs:73-102`).
public struct ThreadGroupRecord: Identifiable, Sendable, Equatable {
    public var id: String { groupID }
    public let groupID: String
    public let environmentID: String
    public let title: String?
    public let ownerMachine: String
    public let projectID: String?
    public let members: [ThreadGroupMemberRecord]
    public let createdBy: String
    public let rollbackOnEmpty: Bool
    public let position: UInt32
    public let revision: UInt64
    public let createdAt: String
    public let updatedAt: String

    public init(
        groupID: String,
        environmentID: String,
        title: String? = nil,
        ownerMachine: String,
        projectID: String? = nil,
        members: [ThreadGroupMemberRecord] = [],
        createdBy: String = "person",
        rollbackOnEmpty: Bool = false,
        position: UInt32 = 0,
        revision: UInt64 = 1,
        createdAt: String = "",
        updatedAt: String = ""
    ) {
        self.groupID = groupID
        self.environmentID = environmentID
        self.title = title
        self.ownerMachine = ownerMachine
        self.projectID = projectID
        self.members = members
        self.createdBy = createdBy
        self.rollbackOnEmpty = rollbackOnEmpty
        self.position = position
        self.revision = revision
        self.createdAt = createdAt
        self.updatedAt = updatedAt
    }

    public var isManualPersonGroup: Bool { createdBy == "person" }

    public func displayTitle(locale: Locale = .current) -> String {
        let trimmed = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmed.isEmpty { return trimmed }
        return GoatL10n.isKoreanLocale(locale) ? "이름 없는 그룹" : "Untitled group"
    }

    public func containsMember(rawThreadID: String, machineID: String? = nil) -> Bool {
        members.contains { member in
            guard member.threadID == rawThreadID else { return false }
            guard let machineID, !machineID.isEmpty else { return true }
            return member.machineID == machineID || member.machineID == ownerMachine || member.machineID == "local"
        }
    }
}

extension ThreadGroupRecord {
    /// The member entry for a thread. `nodeID` is its machine's when that is not the group's own computer. Build 21 kept
    /// some members under the phone's environment ID.
    func member(for thread: ThreadSummary, nodeID: String? = nil) -> ThreadGroupMemberRecord? {
        let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
        return members.first { member in
            guard member.threadID == rawID else { return false }
            return member.machineID == thread.machineID || (nodeID != nil && member.machineID == nodeID)
                || (nodeID == nil && thread.machineID == environmentID && (member.machineID == ownerMachine || member.machineID == "local"))
        }
    }
}

/// The group prompt the Threads tab shows.
enum ThreadGroupPrompt: Equatable {
    case create(environmentID: String, thread: ThreadSummary?)
    case rename(ThreadGroupRecord)
    case delete(ThreadGroupRecord)
}

public struct ThreadGroupDeleteOutcome: Sendable, Equatable {
    public let groupID: String
    public let deleted: Bool

    public init(groupID: String, deleted: Bool) {
        self.groupID = groupID
        self.deleted = deleted
    }
}

public struct ThreadForceStopOutcome: Sendable, Equatable {
    public let threadID: String
    public let status: String
    public let auditID: String?

    public init(threadID: String, status: String, auditID: String? = nil) {
        self.threadID = threadID
        self.status = status
        self.auditID = auditID
    }
}

/// Live `HostFrame::ThreadGroups` event (`packages/goat2-client/src/threadGroups.ts:6-17`).
public enum ThreadGroupsSubscriptionEvent: Sendable, Equatable {
    case snapshot(environmentID: String, subID: String, groups: [ThreadGroupRecord], cursor: String?, nextCursor: String?, hasMore: Bool)
    case refused(environmentID: String, subID: String, code: String, message: String)
}

/// Resolved section projecting a `ThreadGroupRecord` against live `ThreadSummary` cards
/// (`packages/goat2-client/src/threadGroups.ts:32-60`).
public struct ResolvedThreadGroupSection: Identifiable, Sendable, Equatable {
    public var id: String { group.groupID }
    public let group: ThreadGroupRecord
    public let threads: [ThreadSummary]
    public let unresolvedCount: Int
    public let workingCount: Int
    public let needsAttentionCount: Int

    public init(
        group: ThreadGroupRecord,
        threads: [ThreadSummary],
        unresolvedCount: Int,
        workingCount: Int,
        needsAttentionCount: Int
    ) {
        self.group = group
        self.threads = threads
        self.unresolvedCount = unresolvedCount
        self.workingCount = workingCount
        self.needsAttentionCount = needsAttentionCount
    }
}

public enum ThreadGroupResolution {
    /// Applies paginated or full `thread_groups` snapshot updates deterministically
    /// (matching `applyThreadGroupsFrame` in `packages/goat2-client/src/threadGroups.ts:6-18`).
    public static func applyFrame(
        existing: [ThreadGroupRecord],
        incoming: [ThreadGroupRecord],
        cursor: String?
    ) -> [ThreadGroupRecord] {
        let sortedIncoming = incoming.sorted { lhs, rhs in
            if lhs.position != rhs.position { return lhs.position < rhs.position }
            return lhs.groupID < rhs.groupID
        }
        guard let cursor, !cursor.isEmpty else {
            return sortedIncoming
        }
        var seen = Set(existing.map(\.groupID))
        var merged = existing
        for group in sortedIncoming where seen.insert(group.groupID).inserted {
            merged.append(group)
        }
        return merged.sorted { lhs, rhs in
            if lhs.position != rhs.position { return lhs.position < rhs.position }
            return lhs.groupID < rhs.groupID
        }
    }

    /// Resolves `ThreadGroupRecord`s against loaded `ThreadSummary` rows, matching direct and owner-machine cards.
    /// Per `crates/goat2-contracts/src/thread_group.rs:83-85`, when `group.projectID` is absent the group is shown
    /// under every project that holds at least one matching member. A filter also takes the rows it hides out of the
    /// group and its counts (web `sections.ts:29-53`).
    public static func resolveSections(
        groups: [ThreadGroupRecord],
        threads: [ThreadSummary],
        machineFilter: String? = nil,
        projectFilter: String? = nil,
        projectCatalog: ThreadProjectRepositoryCatalog = .empty
    ) -> [ResolvedThreadGroupSection] {
        var byMachineAndRaw: [String: [String: ThreadSummary]] = [:]
        var byRawFallback: [String: ThreadSummary] = [:]
        var ambiguousRawIDs = Set<String>()
        for thread in threads where !thread.isArchived {
            let raw = HostScopedThreadID.rawThreadID(from: thread.id)
            byMachineAndRaw[thread.machineID, default: [:]][raw] = thread
            if byRawFallback[raw] == nil {
                byRawFallback[raw] = thread
            } else if byRawFallback[raw]?.id != thread.id {
                ambiguousRawIDs.insert(raw)
            }
        }
        let targetRepoIdentity = projectFilter.flatMap { ThreadProjectRepositoryCatalog.repositoryIdentity(fromUnifiedKey: $0) }
        let sortedGroups = groups.sorted { lhs, rhs in
            if lhs.position != rhs.position { return lhs.position < rhs.position }
            return lhs.groupID < rhs.groupID
        }
        return sortedGroups.compactMap { group -> ResolvedThreadGroupSection? in
            var matched: [ThreadSummary] = []
            var seenIDs = Set<String>()
            var unresolved = 0
            var working = 0
            var attention = 0
            for member in group.members {
                let card = byMachineAndRaw[member.machineID]?[member.threadID]
                    ?? byMachineAndRaw[group.environmentID]?[member.threadID]
                    // A member names its machine by node ID, and the phone lists a machine it is paired with under its own
                    // environment ID, so a thread ID only one machine has is that member.
                    ?? (member.machineID == "local" || !ambiguousRawIDs.contains(member.threadID) ? byRawFallback[member.threadID] : nil)
                if let card {
                    if let machineFilter, !machineFilter.isEmpty, card.machineID != machineFilter { continue }
                    if let projectFilter, !projectFilter.isEmpty,
                       !projectCatalog.matches(thread: card, selectedProjectKey: projectFilter) { continue }
                    if seenIDs.insert(card.id).inserted {
                        matched.append(card)
                        if card.status == .working || card.status == .waiting || card.runState == .running {
                            working += 1
                        }
                        if card.status == .approval || card.status == .input || card.status == .request {
                            attention += 1
                        }
                    }
                } else {
                    unresolved += 1
                }
            }
            if let machineFilter, !machineFilter.isEmpty, matched.isEmpty {
                let matchesOwner = group.environmentID == machineFilter || group.ownerMachine == machineFilter
                let matchesMember = group.members.contains { $0.machineID == machineFilter }
                guard matchesOwner || matchesMember else { return nil }
            }
            if let projectFilter, !projectFilter.isEmpty {
                let hasMatchingMember = !matched.isEmpty
                if let gp = group.projectID, !gp.isEmpty {
                    let directMatch = gp == projectFilter
                        || projectFilter == "\(group.environmentID):\(gp)"
                        || projectFilter == "\(group.ownerMachine):\(gp)"
                    let repoMatch: Bool = {
                        guard let targetRepoIdentity else { return false }
                        let byEnv = projectCatalog.repositoryIdentity(environmentId: group.environmentID, projectId: gp, cwd: nil)
                        let byOwner = projectCatalog.repositoryIdentity(environmentId: group.ownerMachine, projectId: gp, cwd: nil)
                        return byEnv == targetRepoIdentity || byOwner == targetRepoIdentity
                    }()
                    guard directMatch || repoMatch || hasMatchingMember else { return nil }
                } else {
                    guard hasMatchingMember else { return nil }
                }
            }
            return ResolvedThreadGroupSection(
                group: group,
                threads: matched,
                unresolvedCount: unresolved,
                workingCount: working,
                needsAttentionCount: attention
            )
        }
    }
}

// MARK: - Live Bot Attention Feed (`subscribe_attention` -> `HostFrame::Attention`)

public enum ThreadAttentionKind: String, Sendable, Equatable, Hashable {
    case question
    case approval
    case signIn = "sign_in"
    case failed
    case finished
    case unknown

    public init(wireValue: String) {
        self = ThreadAttentionKind(rawValue: wireValue.lowercased()) ?? .unknown
    }

    public func localizedLabel(locale: Locale = .current) -> String {
        let isKo = GoatL10n.isKoreanLocale(locale)
        switch self {
        case .question: return isKo ? "질문" : "Question"
        case .approval: return isKo ? "승인 필요" : "Approval"
        case .signIn: return isKo ? "로그인 필요" : "Sign in"
        case .failed: return isKo ? "오류" : "Failed"
        case .finished: return isKo ? "완료" : "Finished"
        case .unknown: return isKo ? "알림" : "Attention"
        }
    }
}

public struct ThreadAttentionGapRecord: Sendable, Equatable {
    public let from: UInt64
    public let to: UInt64

    public init(from: UInt64, to: UInt64) {
        self.from = from
        self.to = to
    }
}

public struct ThreadAttentionEventRecord: Identifiable, Sendable, Equatable {
    public var id: String { "\(environmentID)::\(eventID)" }
    public let environmentID: String
    public let botID: String
    public let botName: String
    public let threadID: String
    public let requestID: String?
    public let requestKind: String?
    public let eventID: String
    public let sequence: UInt64
    public let kind: ThreadAttentionKind
    public let generation: Int64
    public let occurredAt: String

    public init(
        environmentID: String,
        botID: String,
        botName: String,
        threadID: String,
        requestID: String? = nil,
        requestKind: String? = nil,
        eventID: String,
        sequence: UInt64,
        kind: ThreadAttentionKind,
        generation: Int64 = 0,
        occurredAt: String = ""
    ) {
        self.environmentID = environmentID
        self.botID = botID
        self.botName = botName
        self.threadID = threadID
        self.requestID = requestID
        self.requestKind = requestKind
        self.eventID = eventID
        self.sequence = sequence
        self.kind = kind
        self.generation = generation
        self.occurredAt = occurredAt
    }

    public var scopedThreadID: String {
        HostScopedThreadID.format(environmentID: environmentID, threadID: threadID)
    }
}

public enum ThreadAttentionSubscriptionEvent: Sendable, Equatable {
    case batch(
        environmentID: String,
        subID: String,
        events: [ThreadAttentionEventRecord],
        gap: ThreadAttentionGapRecord?,
        caughtUp: Bool
    )
    case refused(environmentID: String, subID: String, code: String, message: String)
}

/// Cursor-deduplicating state machine mirroring `AttentionFeedController` (`packages/goat2-client/src/attentionFeed.ts`).
public struct ThreadAttentionCursorReducer: Sendable, Equatable {
    public static let attentionPageSize = 50
    public private(set) var lastSequence: UInt64?
    public private(set) var isReplaying: Bool
    public private(set) var events: [ThreadAttentionEventRecord]
    public private(set) var lastGap: ThreadAttentionGapRecord?

    public init(afterSequence: UInt64? = nil) {
        self.lastSequence = afterSequence
        self.isReplaying = afterSequence == nil
        self.events = []
        self.lastGap = nil
    }

    @discardableResult
    public mutating func apply(
        incoming: [ThreadAttentionEventRecord],
        gap: ThreadAttentionGapRecord?
    ) -> [ThreadAttentionEventRecord] {
        let fresh = incoming.filter { event in
            guard let after = lastSequence else { return true }
            return event.sequence > after
        }
        let caughtUp = incoming.count < Self.attentionPageSize
        if isReplaying && caughtUp {
            isReplaying = false
        }
        var newest = lastSequence
        for event in fresh {
            if let current = newest {
                newest = max(current, event.sequence)
            } else {
                newest = event.sequence
            }
        }
        if let gap {
            lastGap = gap
            if let current = newest {
                newest = max(current, gap.to)
            } else {
                newest = gap.to
            }
        }
        lastSequence = newest
        if !fresh.isEmpty {
            var seen = Set(events.map(\.id))
            for item in fresh where seen.insert(item.id).inserted {
                events.append(item)
            }
            if events.count > 100 {
                events = Array(events.suffix(100))
            }
        }
        return fresh
    }

    public mutating func dismiss(eventID: String) {
        events.removeAll { $0.eventID == eventID || $0.id == eventID }
    }
}
