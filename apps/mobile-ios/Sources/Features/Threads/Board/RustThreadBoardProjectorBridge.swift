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

public struct ThreadBoardApplyUpdateResult: Sendable, Equatable {
    public let revision: UInt64
    public let applied: Bool
    public let ignoreReason: String?

    public init(revision: UInt64, applied: Bool, ignoreReason: String? = nil) {
        self.revision = revision
        self.applied = applied
        self.ignoreReason = ignoreReason
    }
}

public struct ThreadBoardProjectedPatch: Sendable, Equatable {
    public let revision: UInt64
    public let full: Bool
    public let snapshot: ThreadBoardSnapshot
    public let unreadCount: UInt64
    public let lastReadSeq: UInt64
    public let attentionCount: UInt32
}

/// Thin Swift facade over Rust `BoardProjectorHandle` (`crates/goat2-client-ffi/src/board_ffi.rs`).
/// Materializes incremental `FfiBoardPatch` updates (`full == false`) against per-scope stored state
/// so draining after a live update preserves unchanged posts, members, outcomes, channels, and receipts.
public final class RustThreadBoardProjectorBridge: @unchecked Sendable {
    #if canImport(GoatClientCore)
    private struct MaterializedScope {
        var membersByID: [String: ThreadBoardMember] = [:]
        var memberOrder: [String] = []
        var eventsByID: [String: FfiBoardEventRow] = [:]
        var resolvedEventIDs: Set<String> = []
        var outcomesByID: [String: ThreadBoardOutcome] = [:]
        var outcomeOrder: [String] = []
        var channels: [String] = []
    }
    private let handle: BoardProjectorHandle
    private let stateLock = NSLock()
    private var materializedByScope: [ThreadBoardProjectorScope: MaterializedScope] = [:]
    #else
    private struct LocalScopeState {
        var revision: UInt64
        var snapshot: ThreadBoardSnapshot
        var lastReadSeq: UInt64
        var membersByID: [String: ThreadBoardMember]
        var memberIndexByID: [String: Int]
        var postIndexByID: [String: Int]
        var resolvedEventIDs: Set<String>
    }
    private let lock = NSLock()
    private var scopes: [ThreadBoardProjectorScope: LocalScopeState] = [:]
    #endif

    public init() {
        #if canImport(GoatClientCore)
        self.handle = BoardProjectorHandle()
        #endif
    }

    public func resetSnapshot(
        scope: ThreadBoardProjectorScope,
        snapshotJSON: String,
        threadID: String,
        fallbackTitle: String = "Thread board"
    ) throws -> ThreadBoardProjectedPatch {
        #if canImport(GoatClientCore)
        let patch = try handle.resetSnapshotJson(scope: Self.ffiScope(scope), snapshotJson: snapshotJSON)
        return applyAndMaterialize(patch, for: scope, threadID: threadID, fallbackTitle: fallbackTitle)
        #else
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(snapshotJSON),
              let readObj = root["read"] as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: "Invalid board snapshot JSON.")
        }
        let membersResult = root["members"] as? [String: Any]
        let rawMembers = (membersResult?["members"] as? [[String: Any]]) ?? []
        let decodedMembers = rawMembers.compactMap(MobileWireBoardProjector.decodeMember)
        let members = Self.deduplicateLatest(decodedMembers)
        let membersByID = Dictionary(
            members.map { ($0.id, $0) },
            uniquingKeysWith: { _, latest in latest }
        )
        let rawChannels = (root["channels"] as? [[String: Any]])
            ?? (membersResult?["channels"] as? [[String: Any]])
            ?? []
        let channelNames = rawChannels.compactMap { $0["name"] as? String }.filter { !$0.isEmpty }
        let rawReceipts = (root["receipts"] as? [[String: Any]])
            ?? (readObj["resolvedReceipts"] as? [[String: Any]])
            ?? []
        let resolvedIDs = Set(rawReceipts.compactMap { receipt -> String? in
            guard let id = receipt["eventId"] as? String, !id.isEmpty,
                  ((receipt["state"] as? String)?.lowercased() ?? "resolved") == "resolved" else { return nil }
            return id
        })
        let rawEvents = (readObj["events"] as? [[String: Any]]) ?? []
        let untrustedIDs = MobileWireBoardProjector.extractUntrustedEventIDs(from: rawEvents)
        let decodedPosts = rawEvents.compactMap {
            MobileWireBoardProjector.decodeEvent(
                $0, membersByID: membersByID, resolvedEventIDs: resolvedIDs, untrustedEventIDs: untrustedIDs
            )
        }
        let posts = ThreadBoardAttention.linked(Self.deduplicateLatest(decodedPosts), members: members)
        let planObj = ((root["plan"] as? [String: Any])?["plan"] as? [String: Any])
            ?? (root["plan"] as? [String: Any])
        let parsedPlan = planObj.map(MobileWireBoardProjector.decodePlan) ?? (goal: nil, outcomes: [])
        let summaryObj = root["summary"] as? [String: Any]
        let highWater = max(
            LiveGoatCoreClientProjections.uint64Value(readObj["highWater"]).map(Int.init) ?? 0,
            posts.map(\.seq).max() ?? 0
        )
        let readOnly = (summaryObj?["readOnly"] as? Bool) ?? false
        let lastRead = LiveGoatCoreClientProjections.uint64Value(root["lastReadSeq"]) ?? 0
        let snapshot = ThreadBoardSnapshot(
            boardID: scope.boardID, threadID: threadID, title: fallbackTitle,
            goal: parsedPlan.goal, outcomes: parsedPlan.outcomes, members: members, posts: posts,
            channels: channelNames.isEmpty ? ["main"] : channelNames,
            isReadOnly: readOnly, canResolve: !readOnly, highWaterSeq: highWater
        )
        let memberIndexByID = Dictionary(
            members.enumerated().map { ($1.id, $0) },
            uniquingKeysWith: { _, latest in latest }
        )
        let postIndexByID = Dictionary(
            posts.enumerated().map { ($1.id, $0) },
            uniquingKeysWith: { _, latest in latest }
        )
        let rev: UInt64 = lock.withLock {
            let nextRev = (scopes[scope]?.revision ?? 0) &+ 1
            scopes[scope] = LocalScopeState(
                revision: nextRev, snapshot: snapshot, lastReadSeq: lastRead,
                membersByID: membersByID, memberIndexByID: memberIndexByID,
                postIndexByID: postIndexByID, resolvedEventIDs: resolvedIDs
            )
            return nextRev
        }
        let unread = UInt64(posts.filter { UInt64(max(0, $0.seq)) > lastRead }.count)
        let attention = UInt32(posts.filter { !$0.isResolved && ($0.isUrgent || $0.kind == .question) }.count)
        return ThreadBoardProjectedPatch(
            revision: rev, full: true, snapshot: snapshot,
            unreadCount: unread, lastReadSeq: lastRead, attentionCount: attention
        )
        #endif
    }

    public func applyUpdate(
        scope: ThreadBoardProjectorScope,
        updateJSON: String
    ) throws -> ThreadBoardApplyUpdateResult {
        #if canImport(GoatClientCore)
        let result = try handle.applyUpdateJson(scope: Self.ffiScope(scope), updateJson: updateJSON)
        let reason: String? = result.ignored.map { String(describing: $0) }
        return ThreadBoardApplyUpdateResult(revision: result.revision, applied: result.applied, ignoreReason: reason)
        #else
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(updateJSON) else {
            throw GoatCoreError.rpcFailure(message: "Invalid board update JSON.")
        }
        return try lock.withLock {
            guard var state = scopes[scope] else {
                throw GoatCoreError.rpcFailure(message: "Board scope is not attached.")
            }
            let kind = ((root["type"] as? String) ?? (root["updateType"] as? String) ?? "").lowercased()
            switch kind {
            case "event":
                guard let ev = root["event"] as? [String: Any],
                      let post = MobileWireBoardProjector.decodeEvent(
                          ev, membersByID: state.membersByID, resolvedEventIDs: state.resolvedEventIDs,
                          untrustedEventIDs: MobileWireBoardProjector.extractUntrustedEventIDs(from: [ev])
                      ) else {
                    return ThreadBoardApplyUpdateResult(revision: state.revision, applied: false, ignoreReason: "unchanged")
                }
                if state.postIndexByID[post.id] != nil {
                    return ThreadBoardApplyUpdateResult(revision: state.revision, applied: false, ignoreReason: "duplicateEvent")
                }
                var posts = state.snapshot.posts
                state.postIndexByID[post.id] = posts.count
                posts.append(post)
                if post.replyToEventID != nil || ThreadBoardAttention.affectsOthers(post) {
                    posts = ThreadBoardAttention.linked(posts, members: state.snapshot.members)
                }
                state.snapshot = state.snapshot.with(posts: posts, highWaterSeq: max(state.snapshot.highWaterSeq, post.seq))
            case "member":
                guard let memObj = root["membership"] as? [String: Any],
                      let member = MobileWireBoardProjector.decodeMember(memObj) else {
                    return ThreadBoardApplyUpdateResult(revision: state.revision, applied: false, ignoreReason: "unchanged")
                }
                state.membersByID[member.id] = member
                var members = state.snapshot.members
                if let existingIdx = state.memberIndexByID[member.id], existingIdx < members.count {
                    members[existingIdx] = member
                } else {
                    state.memberIndexByID[member.id] = members.count
                    members.append(member)
                }
                state.snapshot = state.snapshot.with(members: members)
            case "receipt":
                guard let receipt = root["receipt"] as? [String: Any],
                      let evID = receipt["eventId"] as? String, !evID.isEmpty else {
                    return ThreadBoardApplyUpdateResult(revision: state.revision, applied: false, ignoreReason: "unchanged")
                }
                if ((receipt["state"] as? String)?.lowercased() ?? "") == "resolved" {
                    state.resolvedEventIDs.insert(evID)
                    if let idx = state.postIndexByID[evID], idx < state.snapshot.posts.count {
                        var updatedPosts = state.snapshot.posts
                        updatedPosts[idx] = updatedPosts[idx].resolving()
                        state.snapshot = state.snapshot.with(posts: updatedPosts)
                    }
                }
            case "plan":
                if let planObj = ((root["plan"] as? [String: Any])?["plan"] as? [String: Any]) ?? (root["plan"] as? [String: Any]) {
                    let parsed = MobileWireBoardProjector.decodePlan(planObj)
                    state.snapshot = state.snapshot.with(goal: .some(parsed.goal), outcomes: parsed.outcomes)
                }
            default:
                return ThreadBoardApplyUpdateResult(revision: state.revision, applied: false, ignoreReason: "unchanged")
            }
            state.revision &+= 1
            scopes[scope] = state
            return ThreadBoardApplyUpdateResult(revision: state.revision, applied: true)
        }
        #endif
    }

    public func drainSnapshot(
        scope: ThreadBoardProjectorScope,
        fromRevision: UInt64,
        threadID: String,
        fallbackTitle: String = "Thread board"
    ) throws -> ThreadBoardProjectedPatch? {
        #if canImport(GoatClientCore)
        guard let patch = try handle.drainPatch(scope: Self.ffiScope(scope), fromRevision: fromRevision) else {
            return nil
        }
        return applyAndMaterialize(patch, for: scope, threadID: threadID, fallbackTitle: fallbackTitle)
        #else
        return try lock.withLock {
            guard let state = scopes[scope] else {
                throw GoatCoreError.rpcFailure(message: "Board scope is not attached.")
            }
            guard state.revision > fromRevision else { return nil }
            let unread = UInt64(state.snapshot.posts.filter { UInt64(max(0, $0.seq)) > state.lastReadSeq }.count)
            let attention = UInt32(state.snapshot.posts.filter { !$0.isResolved && ($0.isUrgent || $0.kind == .question) }.count)
            return ThreadBoardProjectedPatch(
                revision: state.revision, full: true, snapshot: state.snapshot,
                unreadCount: unread, lastReadSeq: state.lastReadSeq, attentionCount: attention
            )
        }
        #endif
    }

    @discardableResult
    public func markRead(scope: ThreadBoardProjectorScope, seq: UInt64) throws -> Bool {
        #if canImport(GoatClientCore)
        return try handle.markRead(scope: Self.ffiScope(scope), seq: seq)
        #else
        return try lock.withLock {
            guard var state = scopes[scope] else {
                throw GoatCoreError.rpcFailure(message: "Board scope is not attached.")
            }
            guard seq > state.lastReadSeq else { return false }
            state.lastReadSeq = seq
            state.revision &+= 1
            scopes[scope] = state
            return true
        }
        #endif
    }

    @discardableResult
    public func removeScope(scope: ThreadBoardProjectorScope) throws -> Bool {
        #if canImport(GoatClientCore)
        let removed = try handle.removeScope(scope: Self.ffiScope(scope))
        stateLock.withLock { _ = materializedByScope.removeValue(forKey: scope) }
        return removed
        #else
        return lock.withLock { scopes.removeValue(forKey: scope) != nil }
        #endif
    }

    public func revision(scope: ThreadBoardProjectorScope) throws -> UInt64? {
        #if canImport(GoatClientCore)
        return try handle.revision(scope: Self.ffiScope(scope))
        #else
        return lock.withLock { scopes[scope]?.revision }
        #endif
    }

    public func scopeCount() throws -> UInt32 {
        #if canImport(GoatClientCore)
        return try handle.scopeCount()
        #else
        return lock.withLock { UInt32(scopes.count) }
        #endif
    }

    #if !canImport(GoatClientCore)
    private static func deduplicateLatest<T: Identifiable>(_ items: [T]) -> [T] {
        guard items.count > 1 else { return items }
        var lastIndexByID: [T.ID: Int] = [:]
        lastIndexByID.reserveCapacity(items.count)
        var hasDuplicate = false
        for (idx, item) in items.enumerated() {
            if lastIndexByID.updateValue(idx, forKey: item.id) != nil {
                hasDuplicate = true
            }
        }
        guard hasDuplicate else { return items }
        var unique: [T] = []
        unique.reserveCapacity(lastIndexByID.count)
        for (idx, item) in items.enumerated() where lastIndexByID[item.id] == idx {
            unique.append(item)
        }
        return unique
    }
    #endif

    #if canImport(GoatClientCore)
    private static func ffiScope(_ scope: ThreadBoardProjectorScope) -> FfiBoardScope {
        FfiBoardScope(
            accountGeneration: scope.accountGeneration,
            environmentId: scope.environmentID,
            machineId: scope.machineID,
            boardId: scope.boardID,
            epoch: scope.epoch
        )
    }

    private func applyAndMaterialize(
        _ patch: FfiBoardPatch,
        for scope: ThreadBoardProjectorScope,
        threadID: String,
        fallbackTitle: String
    ) -> ThreadBoardProjectedPatch {
        let materialized: MaterializedScope = stateLock.withLock {
            var state = patch.full ? MaterializedScope() : (materializedByScope[scope] ?? MaterializedScope())
            // Apply removals first per `FfiBoardPatch` contract (`board_ffi.rs:581`).
            if !patch.full {
                if !patch.removedMemberIds.isEmpty {
                    let removedMembers = Set(patch.removedMemberIds)
                    for id in removedMembers {
                        state.membersByID.removeValue(forKey: id)
                    }
                    state.memberOrder.removeAll { removedMembers.contains($0) }
                }
                for id in patch.removedEventIds {
                    state.eventsByID.removeValue(forKey: id)
                    state.resolvedEventIDs.remove(id)
                }
                if !patch.removedOutcomeIds.isEmpty {
                    let removedOutcomes = Set(patch.removedOutcomeIds)
                    for id in removedOutcomes {
                        state.outcomesByID.removeValue(forKey: id)
                    }
                    state.outcomeOrder.removeAll { removedOutcomes.contains($0) }
                }
                if !patch.removedChannelNames.isEmpty {
                    let removedChannels = Set(patch.removedChannelNames)
                    state.channels.removeAll { removedChannels.contains($0) }
                }
            }
            for row in patch.members {
                let member = Self.mapMember(row)
                if state.membersByID[member.id] == nil { state.memberOrder.append(member.id) }
                state.membersByID[member.id] = member
            }
            for receipt in patch.receipts where receipt.state == .resolved {
                state.resolvedEventIDs.insert(receipt.eventId)
            }
            for ev in patch.events {
                state.eventsByID[ev.eventId] = ev
            }
            for row in patch.outcomes {
                let outcome = Self.mapOutcome(row)
                if state.outcomesByID[outcome.id] == nil { state.outcomeOrder.append(outcome.id) }
                state.outcomesByID[outcome.id] = outcome
            }
            for ch in patch.channels where !ch.name.isEmpty {
                if !state.channels.contains(ch.name) { state.channels.append(ch.name) }
            }
            materializedByScope[scope] = state
            return state
        }

        let members = materialized.memberOrder.compactMap { materialized.membersByID[$0] }
        let sortedEvents = materialized.eventsByID.values.sorted {
            $0.seq != $1.seq ? $0.seq < $1.seq : $0.eventId < $1.eventId
        }
        let posts = ThreadBoardAttention.linked(
            sortedEvents.map {
                Self.mapEvent($0, membersByID: materialized.membersByID, resolvedIDs: materialized.resolvedEventIDs)
            },
            members: members
        )
        let outcomes = materialized.outcomeOrder.compactMap { materialized.outcomesByID[$0] }
        let goal = patch.summary.goal.map { ThreadBoardGoal(title: $0.title, summary: $0.line) }
        let snapshot = ThreadBoardSnapshot(
            boardID: patch.summary.boardId,
            threadID: threadID,
            title: fallbackTitle,
            goal: goal,
            outcomes: outcomes,
            members: members,
            posts: posts,
            channels: materialized.channels.isEmpty ? ["main"] : materialized.channels,
            isReadOnly: patch.summary.readOnly,
            canResolve: !patch.summary.readOnly,
            highWaterSeq: Int(clamping: patch.summary.highWaterSeq)
        )
        return ThreadBoardProjectedPatch(
            revision: patch.revision,
            full: patch.full,
            snapshot: snapshot,
            unreadCount: patch.summary.unreadCount,
            lastReadSeq: patch.summary.lastReadSeq,
            attentionCount: patch.summary.attentionCount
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
    #endif
}
