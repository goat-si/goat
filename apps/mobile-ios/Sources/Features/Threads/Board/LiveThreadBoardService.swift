import Foundation

/// Live Thread Board transport backed by canonical `board_action` (`BoardWsAction`),
/// `subscribe_board` (`reqId` without `clientRequestId`), `HostFrame::BoardUpdate` push frames,
/// and Rust `BoardProjectorHandle` (`RustThreadBoardProjectorBridge`) with strict per-board host isolation.
public final class LiveThreadBoardService: ThreadBoardServiceProtocol, @unchecked Sendable {
    private let client: any GoatCoreClientProtocol
    private let projector: RustThreadBoardProjectorBridge
    private let scopeLock = NSLock()
    private var scopeByBoardID: [String: ThreadBoardProjectorScope] = [:]
    /// Board member id to its thread. A nil entry was asked for and is not on the board.
    private var memberThreadsByBoardID: [String: [String: MemberThread?]] = [:]

    private struct MemberThread: Sendable {
        let threadKey: String
        /// Runs on the board's own machine, so it can be opened even before this phone lists it.
        let isOnBoardMachine: Bool
    }

    public init(
        client: any GoatCoreClientProtocol,
        projector: RustThreadBoardProjectorBridge = RustThreadBoardProjectorBridge()
    ) {
        self.client = client
        self.projector = projector
    }

    private static func encodeBoardPayload(
        _ payload: [String: Any],
        remoteMachine: RemoteMachineWireTarget?
    ) -> String {
        var wire = payload
        if let remoteMachine {
            wire["machine"] = remoteMachine.wireObject
        }
        return LiveGoatCoreClientProjections.encodeJSON(wire)
    }

    public func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot {
        let live = try await mobileLiveClient(client)
        let route = try live.resolveDevSurfaceThreadRoute(scopedOrRawThreadID: threadID)
        let envID = route.transportEnvID
        let logicalEnvID = route.logicalEnvID
        let rawThreadID = route.rawThreadID
        let remoteMachine = route.remoteMachine

        let listParams = Self.encodeBoardPayload([
            "action": ["action": "list_for_thread", "threadId": rawThreadID],
        ], remoteMachine: remoteMachine)
        let listRaw = try await live.performCanonicalRPC(
            environmentID: envID, method: "board_action", paramsJSON: listParams, clientRequestID: UUID().uuidString
        )
        let listRoot = LiveGoatCoreClientProjections.parseJSONObject(listRaw) ?? [:]
        let listActionObj = (listRoot["boardAction"] as? [String: Any]) ?? listRoot
        let listResultObj = (listActionObj["result"] as? [String: Any]) ?? listActionObj
        let listedBoards = (listResultObj["boards"] as? [[String: Any]]) ?? []
        let summaryObj = listedBoards.first?["summary"] as? [String: Any]
        let discoveredBoardID = (summaryObj?["boardId"] as? String)
            ?? live.frames.botSettings.boardEvents.cachedBoardID(environmentID: logicalEnvID, rawThreadID: rawThreadID)
            ?? "brd_\(rawThreadID)"

        live.frames.botSettings.boardEvents.recordBoardMapping(
            environmentID: envID,
            boardID: discoveredBoardID,
            rawThreadID: rawThreadID,
            logicalEnvironmentID: logicalEnvID,
            remoteMachine: remoteMachine
        )
        wireBoardBrokerLifecycleCallbacks(live: live)

        let subParams = Self.encodeBoardPayload(["boardId": discoveredBoardID, "v2": true], remoteMachine: remoteMachine)
        let subRaw: String?
        do {
            subRaw = try await live.performCanonicalRPC(
                environmentID: envID, method: "subscribe_board", paramsJSON: subParams, clientRequestID: nil
            )
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            GoatCoreLog.warning("subscribe_board failed for \(discoveredBoardID): \(error.localizedDescription)")
            subRaw = nil
        }
        let subRoot = LiveGoatCoreClientProjections.parseJSONObject(subRaw)
        let subSummary = ((subRoot?["boardSubscription"] as? [String: Any])?["summary"] as? [String: Any]) ?? summaryObj
        let fallbackTitle = (subSummary?["title"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "Thread board"
        let initialHW = LiveGoatCoreClientProjections.uint64Value(subSummary?["highWater"]).map(Int.init) ?? 0

        let loaded = try await Self.loadFullBoardSnapshotStatic(
            live: live,
            projector: projector,
            environmentID: envID,
            logicalEnvironmentID: logicalEnvID,
            remoteMachine: remoteMachine,
            boardID: discoveredBoardID,
            threadID: threadID,
            fallbackTitle: fallbackTitle,
            initialHighWater: initialHW,
            summaryObj: subSummary
        )
        if let scope = loaded.scope {
            scopeLock.withLock { scopeByBoardID[discoveredBoardID] = scope }
        }
        live.frames.botSettings.boardEvents.recordSnapshot(environmentID: envID, snapshot: loaded.snapshot)
        return loaded.snapshot
    }

    private func wireBoardBrokerLifecycleCallbacks(live: LiveGoatCoreClient) {
        let broker = live.frames.botSettings.boardEvents
        let projector = self.projector
        broker.setLifecycleCallbacks(
            onResyncNeeded: { [weak live, weak self] envID, boardID in
                guard let live else { return }
                let boardRoute = live.frames.botSettings.boardEvents.boardRoute(forBoardID: boardID)
                let transportEnvID = boardRoute?.transportEnvironmentID ?? envID
                let logicalEnvID = boardRoute?.logicalEnvironmentID ?? envID
                let remoteMachine = boardRoute?.remoteMachine
                Task.detached(priority: .userInitiated) {
                    let existing = live.frames.botSettings.boardEvents.cachedSnapshot(environmentID: transportEnvID, boardID: boardID)
                    do {
                        let refreshed = try await Self.loadFullBoardSnapshotStatic(
                            live: live,
                            projector: projector,
                            environmentID: transportEnvID,
                            logicalEnvironmentID: logicalEnvID,
                            remoteMachine: remoteMachine,
                            boardID: boardID,
                            threadID: existing?.threadID ?? "",
                            fallbackTitle: existing?.title ?? "Thread board"
                        )
                        if let scope = refreshed.scope {
                            self?.scopeLock.withLock { self?.scopeByBoardID[boardID] = scope }
                        }
                        live.frames.botSettings.boardEvents.recordSnapshot(environmentID: transportEnvID, snapshot: refreshed.snapshot)
                        var subPayload: [String: Any] = ["boardId": boardID, "v2": true]
                        if let epoch = refreshed.epoch, !epoch.isEmpty {
                            subPayload["epoch"] = epoch
                            subPayload["afterSeq"] = refreshed.snapshot.highWaterSeq
                        }
                        _ = try await live.performCanonicalRPC(
                            environmentID: transportEnvID,
                            method: "subscribe_board",
                            paramsJSON: Self.encodeBoardPayload(subPayload, remoteMachine: remoteMachine),
                            clientRequestID: nil
                        )
                    } catch is CancellationError {
                        return
                    } catch {
                        GoatCoreLog.warning("Board resync failed for \(boardID): \(error.localizedDescription)")
                    }
                }
            },
            onLastSubscriberRemoved: { [weak live, weak self] envID, boardID in
                if let scope = self?.scopeLock.withLock({ self?.scopeByBoardID.removeValue(forKey: boardID) }) {
                    do {
                        _ = try projector.removeScope(scope: scope)
                    } catch {
                        GoatCoreLog.warning("Board projector removeScope failed for \(boardID): \(error.localizedDescription)")
                    }
                }
                guard let live else { return }
                let boardRoute = live.frames.botSettings.boardEvents.boardRoute(forBoardID: boardID)
                let transportEnvID = boardRoute?.transportEnvironmentID ?? envID
                let remoteMachine = boardRoute?.remoteMachine
                Task.detached(priority: .utility) {
                    do {
                        _ = try await live.performCanonicalRPC(
                            environmentID: transportEnvID,
                            method: "unsubscribe_board",
                            paramsJSON: Self.encodeBoardPayload(["boardId": boardID], remoteMachine: remoteMachine),
                            clientRequestID: nil
                        )
                    } catch is CancellationError {
                        return
                    } catch {
                        GoatCoreLog.warning("unsubscribe_board failed for \(boardID): \(error.localizedDescription)")
                    }
                }
            }
        )
    }

    private static func loadFullBoardSnapshotStatic(
        live: LiveGoatCoreClient,
        projector: RustThreadBoardProjectorBridge,
        environmentID envID: String,
        logicalEnvironmentID: String? = nil,
        remoteMachine: RemoteMachineWireTarget? = nil,
        boardID discoveredBoardID: String,
        threadID: String,
        fallbackTitle: String,
        initialHighWater: Int = 0,
        summaryObj: [String: Any]? = nil
    ) async throws -> (snapshot: ThreadBoardSnapshot, epoch: String?, scope: ThreadBoardProjectorScope?) {
        func unwrapResult(_ raw: String?) -> [String: Any]? {
            guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return nil }
            let actionRes = (root["boardAction"] as? [String: Any]) ?? root
            return (actionRes["result"] as? [String: Any]) ?? actionRes
        }

        let membersRaw = try await live.performCanonicalRPC(
            environmentID: envID, method: "board_action",
            paramsJSON: Self.encodeBoardPayload([
                "action": ["action": "members", "input": ["boardId": discoveredBoardID, "includeInactive": true]],
            ], remoteMachine: remoteMachine),
            clientRequestID: UUID().uuidString
        )
        guard let membersObj = unwrapResult(membersRaw) else {
            throw GoatCoreError.rpcFailure(message: "Invalid board members response for '\(discoveredBoardID)'.")
        }
        let readRaw = try await live.performCanonicalRPC(
            environmentID: envID, method: "board_action",
            paramsJSON: Self.encodeBoardPayload([
                "action": ["action": "read", "input": ["boardId": discoveredBoardID]],
            ], remoteMachine: remoteMachine),
            clientRequestID: UUID().uuidString
        )
        guard let readObj = unwrapResult(readRaw) else {
            throw GoatCoreError.rpcFailure(message: "Invalid board read response for '\(discoveredBoardID)'.")
        }
        let planRaw = try await live.performCanonicalRPC(
            environmentID: envID, method: "board_action",
            paramsJSON: Self.encodeBoardPayload([
                "action": ["action": "plan_read", "input": ["boardId": discoveredBoardID]],
            ], remoteMachine: remoteMachine),
            clientRequestID: UUID().uuidString
        )
        guard let planResultObj = unwrapResult(planRaw) else {
            throw GoatCoreError.rpcFailure(message: "Invalid board plan response for '\(discoveredBoardID)'.")
        }

        let boardEpoch = (readObj["epoch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty
        let machineID = logicalEnvironmentID ?? remoteMachine?.nodeID ?? envID
        let scope = boardEpoch.map {
            ThreadBoardProjectorScope(
                accountGeneration: 1,
                environmentID: envID,
                machineID: machineID,
                boardID: discoveredBoardID,
                epoch: $0
            )
        }

        // Route canonical BoardSnapshotJson through Rust `BoardProjectorHandle` when available.
        if let scope {
            var envelope: [String: Any] = [
                "read": readObj,
                "members": membersObj,
                "plan": planResultObj,
            ]
            if let summaryObj { envelope["summary"] = summaryObj }
            if let resolvedReceipts = readObj["resolvedReceipts"] as? [[String: Any]], !resolvedReceipts.isEmpty {
                envelope["receipts"] = resolvedReceipts
            }
            let combinedJSON = LiveGoatCoreClientProjections.encodeJSON(envelope)
            do {
                let projected = try projector.resetSnapshot(
                    scope: scope,
                    snapshotJSON: combinedJSON,
                    threadID: threadID,
                    fallbackTitle: fallbackTitle
                )
                let hw = max(initialHighWater, projected.snapshot.highWaterSeq)
                return (named(projected.snapshot.with(highWaterSeq: hw), live: live), boardEpoch, scope)
            } catch {
                GoatCoreLog.warning("BoardProjectorHandle.resetSnapshot failed for \(discoveredBoardID): \(error)")
            }
        }

        // Fallback projection delegating to shared `MobileWireBoardProjector` decoders.
        let members = ThreadBoardViewModel.deduplicateLatest(
            ((membersObj["members"] as? [[String: Any]]) ?? []).compactMap(MobileWireBoardProjector.decodeMember)
        )
        let membersByID = Dictionary(members.map { ($0.id, $0) }, uniquingKeysWith: { _, latest in latest })
        let channelNames = ((membersObj["channels"] as? [[String: Any]]) ?? [])
            .compactMap { $0["name"] as? String }.filter { !$0.isEmpty }
        let resolvedIDs = Set(((readObj["resolvedReceipts"] as? [[String: Any]]) ?? []).compactMap { receipt -> String? in
            guard let id = receipt["eventId"] as? String, !id.isEmpty,
                  ((receipt["state"] as? String)?.lowercased() ?? "resolved") == "resolved" else { return nil }
            return id
        })
        let rawEvents = (readObj["events"] as? [[String: Any]]) ?? []
        let untrustedIDs = MobileWireBoardProjector.extractUntrustedEventIDs(from: rawEvents)
        let posts = rawEvents.compactMap {
            MobileWireBoardProjector.decodeEvent(
                $0, membersByID: membersByID, resolvedEventIDs: resolvedIDs, untrustedEventIDs: untrustedIDs
            )
        }
        let parsedPlan = (planResultObj["plan"] as? [String: Any]).map(MobileWireBoardProjector.decodePlan)
            ?? (goal: nil, outcomes: [])
        let hw = max(
            initialHighWater,
            LiveGoatCoreClientProjections.uint64Value(readObj["highWater"]).map(Int.init) ?? 0,
            posts.map(\.seq).max() ?? 0
        )
        let snapshot = ThreadBoardSnapshot(
            boardID: discoveredBoardID,
            threadID: threadID,
            title: fallbackTitle,
            goal: parsedPlan.goal,
            outcomes: parsedPlan.outcomes,
            members: members,
            posts: posts,
            channels: channelNames.isEmpty ? ["main"] : channelNames,
            isReadOnly: false,
            canResolve: true,
            highWaterSeq: hw
        )
        return (named(snapshot, live: live), boardEpoch, scope)
    }

    /// Titles for the members that have none yet, from the threads this phone lists.
    private static func named(_ snapshot: ThreadBoardSnapshot, live: LiveGoatCoreClient) -> ThreadBoardSnapshot {
        let untitled = Set(snapshot.members.compactMap { member in
            member.threadTitle == nil ? member.threadKey.map(HostScopedThreadID.rawThreadID(from:)) : nil
        })
        return untitled.isEmpty ? snapshot : snapshot.named(live.frames.threadTitles(ofRawIDs: untitled))
    }

    public func postMessage(
        boardID: String,
        draft: ThreadBoardPostDraft,
        clientRequestID: String
    ) async throws -> ThreadBoardPost {
        let live = try await mobileLiveClient(client)
        guard let boardRoute = live.frames.botSettings.boardEvents.boardRoute(forBoardID: boardID) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Board '\(boardID)' is not bound to an active host; reload the board first."))
        }
        let wireKind: String = switch draft.kind {
        case .update: "progress"
        case .question: "ask"
        case .urgent: "emergency"
        case .instruction: "instruction"
        case .answer: "answer"
        case .done: "done"
        }
        var input: [String: Any] = [
            "boardId": boardID,
            "kind": wireKind,
            "text": draft.body,
            "urgent": draft.isUrgent || draft.kind == .urgent,
            "clientRequestId": clientRequestID,
            "channel": draft.channel.isEmpty ? "main" : draft.channel,
        ]
        if let target = draft.targetMemberID, !target.isEmpty {
            input["to"] = [target]
        } else {
            input["broadcast"] = true
        }
        if let replyToSeq = draft.replyToSeq {
            guard let parent = live.frames.botSettings.boardEvents
                .cachedSnapshot(environmentID: boardRoute.transportEnvironmentID, boardID: boardID)?
                .posts.first(where: { $0.seq == replyToSeq }) else { throw ThreadBoardError.postNotFound }
            input["replyTo"] = parent.id
        }
        let raw = try await live.performCanonicalRPC(
            environmentID: boardRoute.transportEnvironmentID,
            method: "board_action",
            paramsJSON: Self.encodeBoardPayload(["action": ["action": "post", "input": input]], remoteMachine: boardRoute.remoteMachine),
            clientRequestID: clientRequestID
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let actionRes = (root["boardAction"] as? [String: Any]) ?? root
        let resultObj = (actionRes["result"] as? [String: Any]) ?? actionRes
        let eventObj = (resultObj["event"] as? [String: Any]) ?? resultObj
        if let parsed = MobileWireBoardProjector.decodeEvent(eventObj, membersByID: [:], resolvedEventIDs: []) {
            return parsed
        }
        return ThreadBoardPost(
            id: (eventObj["eventId"] as? String) ?? (eventObj["id"] as? String) ?? UUID().uuidString,
            seq: (eventObj["seq"] as? Int) ?? 1,
            authorID: (eventObj["authorMemberId"] as? String) ?? "owner",
            authorName: (eventObj["authorAlias"] as? String) ?? "You",
            kind: draft.kind,
            body: draft.body,
            channel: draft.channel.isEmpty ? "main" : draft.channel,
            isUrgent: draft.isUrgent || draft.kind == .urgent
        )
    }

    public func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost {
        let live = try await mobileLiveClient(client)
        guard let boardRoute = live.frames.botSettings.boardEvents.boardRoute(forBoardID: boardID) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Board '\(boardID)' is not bound to an active host; reload the board first."))
        }
        _ = try await live.performCanonicalRPC(
            environmentID: boardRoute.transportEnvironmentID,
            method: "board_action",
            paramsJSON: Self.encodeBoardPayload([
                "action": ["action": "ack", "input": ["boardId": boardID, "eventId": postID, "state": "resolved"]],
            ], remoteMachine: boardRoute.remoteMachine),
            clientRequestID: UUID().uuidString
        )
        if let existing = live.frames.botSettings.boardEvents
            .cachedSnapshot(environmentID: boardRoute.transportEnvironmentID, boardID: boardID)?
            .posts.first(where: { $0.id == postID }) {
            return existing.resolving()
        }
        return ThreadBoardPost(
            id: postID, seq: 0, authorID: "owner", authorName: "Resolved",
            kind: .update, body: "", isResolved: true
        )
    }

    public func markRead(boardID: String, seq: Int) async throws {
        // `BoardWsAction` has no wire `mark_read`; advance the local Rust `BoardProjectorHandle` watermark.
        guard seq > 0, let scope = scopeLock.withLock({ scopeByBoardID[boardID] }) else { return }
        _ = try projector.markRead(scope: scope, seq: UInt64(seq))
    }

    public func subscribeUpdates(boardID: String) async -> AsyncStream<ThreadBoardLiveUpdate> {
        guard let live = try? await mobileLiveClient(client),
              let envID = live.frames.botSettings.boardEvents.environmentID(forBoardID: boardID) else {
            return AsyncStream { $0.finish() }
        }
        wireBoardBrokerLifecycleCallbacks(live: live)
        let broker = live.frames.botSettings.boardEvents
        let updates = broker.subscribe(environmentID: envID, boardID: boardID)
        // A member that joins while the board is open arrives without a title.
        return AsyncStream { continuation in
            let task = Task.detached(priority: .userInitiated) {
                for await update in updates {
                    switch update {
                    case .snapshotReplaced(let snapshot):
                        continuation.yield(.snapshotReplaced(Self.named(snapshot, live: live)))
                    case .postUpserted(var post):
                        if let board = broker.cachedSnapshot(environmentID: envID, boardID: boardID),
                           let author = Self.named(board, live: live).members.first(where: { $0.id == post.authorID }) {
                            post.authorName = author.displayName
                        }
                        continuation.yield(.postUpserted(post))
                    case .readReceipt:
                        continuation.yield(update)
                    }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    static func parseBoardPlan(_ planObj: [String: Any]) -> (goal: ThreadBoardGoal?, outcomes: [ThreadBoardOutcome]) {
        MobileWireBoardProjector.decodePlan(planObj)
    }

    static func parseBoardEvent(
        _ ev: [String: Any],
        membersByID: [String: ThreadBoardMember] = [:],
        resolvedEventIDs: Set<String> = []
    ) -> ThreadBoardPost? {
        MobileWireBoardProjector.decodeEvent(ev, membersByID: membersByID, resolvedEventIDs: resolvedEventIDs)
    }

    static func parseBoardMember(_ obj: [String: Any]) -> ThreadBoardMember? {
        MobileWireBoardProjector.decodeMember(obj)
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

extension LiveGoatCoreClientFrames {
    /// The titles of these threads on any listed machine. A thread id names one thread everywhere.
    func threadTitles(ofRawIDs ids: Set<String>) -> [String: String] {
        lock.withLock {
            var best: [String: CardEntry] = [:]
            for cards in cardsByEnv.values {
                for entry in cards.values {
                    let raw = HostScopedThreadID.rawThreadID(from: entry.summary.id)
                    guard ids.contains(raw) else { continue }
                    if let current = best[raw], !Self.shouldPreferCard(entry, over: current) { continue }
                    best[raw] = entry
                }
            }
            return best.compactMapValues { entry in
                let title = entry.summary.title.trimmingCharacters(in: .whitespacesAndNewlines)
                // The name the card parser gives a thread that has none.
                return title.isEmpty || title == "Untitled thread" ? nil : title
            }
        }
    }
}

// MARK: - Plan (P1-41)

extension LiveThreadBoardService: ThreadBoardPlanEditing {
    private static func boundRoute(_ live: LiveGoatCoreClient, boardID: String) throws -> LiveBoardEventBroker.BoardRoute {
        guard let route = live.frames.botSettings.boardEvents.boardRoute(forBoardID: boardID) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Board '\(boardID)' is not bound to an active host; reload the board first."))
        }
        return route
    }

    private static func boardResult(_ raw: String?) -> [String: Any] {
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let action = (root["boardAction"] as? [String: Any]) ?? root
        return (action["result"] as? [String: Any]) ?? action
    }

    private static func canOperate(_ live: LiveGoatCoreClient, transportEnvironmentID: String) -> Bool {
        let connected = live.lock.withLock { live.socketIDByEnv[transportEnvironmentID] != nil }
        return live.frames.botSettings.snapshot(for: transportEnvironmentID).canOperate(connected: connected)
    }

    public func canEditPlan(boardID: String) async -> Bool {
        guard let live = try? await mobileLiveClient(client), let route = try? Self.boundRoute(live, boardID: boardID) else { return false }
        return Self.canOperate(live, transportEnvironmentID: route.transportEnvironmentID)
    }

    /// The host answers without channel and members until this connection watches the board with v2, and a later save
    /// would then erase them (goat2-host-ws board.rs v2_for). So the watch is set first, on the same socket.
    public func readPlan(boardID: String) async throws -> ThreadBoardPlanDocument {
        let live = try await mobileLiveClient(client)
        let route = try Self.boundRoute(live, boardID: boardID)
        let socketID = try live.requireAttachedSocket(for: route.transportEnvironmentID)
        var watch: [String: Any] = ["boardId": boardID, "v2": true]
        if let scope = scopeLock.withLock({ scopeByBoardID[boardID] }),
           let seq = live.frames.botSettings.boardEvents
               .cachedSnapshot(environmentID: route.transportEnvironmentID, boardID: boardID)?.highWaterSeq {
            watch["epoch"] = scope.epoch
            watch["afterSeq"] = seq
        }
        _ = try await live.performCanonicalRPC(
            environmentID: route.transportEnvironmentID, method: "subscribe_board",
            paramsJSON: Self.encodeBoardPayload(watch, remoteMachine: route.remoteMachine),
            clientRequestID: nil, expectedSocketID: socketID
        )
        let raw = try await live.performCanonicalRPC(
            environmentID: route.transportEnvironmentID, method: "board_action",
            paramsJSON: Self.encodeBoardPayload(
                ["action": ["action": "plan_read", "input": ["boardId": boardID]]], remoteMachine: route.remoteMachine
            ),
            clientRequestID: UUID().uuidString, expectedSocketID: socketID
        )
        guard let plan = Self.boardResult(raw)["plan"] as? [String: Any],
              let revision = LiveGoatCoreClientProjections.uint64Value(plan["revision"]) else {
            throw ThreadBoardPlanError.unreadable
        }
        let goal = (plan["goal"] as? [String: Any]).map {
            ThreadBoardGoal(title: ($0["title"] as? String) ?? "", summary: ($0["line"] as? String) ?? "")
        }
        // An outcome this phone cannot read must stop the edit, since saving replaces the whole list.
        let outcomes = try ((plan["outcomes"] as? [[String: Any]]) ?? []).map { item in
            guard let id = item["id"] as? String, let text = item["text"] as? String else { throw ThreadBoardPlanError.unreadable }
            return ThreadBoardPlanOutcomeDraft(
                id: id, text: text, channel: item["channel"] as? String, members: (item["members"] as? [String]) ?? []
            )
        }
        return ThreadBoardPlanDocument(boardID: boardID, revision: revision, goal: goal, outcomes: outcomes)
    }

    public func updatePlan(
        boardID: String,
        expectedRevision: UInt64,
        goal: ThreadBoardGoal?,
        outcomes: [ThreadBoardPlanOutcomeDraft]
    ) async throws -> ThreadBoardPlanDocument {
        let live = try await mobileLiveClient(client)
        let route = try Self.boundRoute(live, boardID: boardID)
        var input: [String: Any] = [
            "boardId": boardID,
            "expectedRevision": expectedRevision,
            "outcomes": outcomes.map { item in
                var wire: [String: Any] = ["id": item.id, "text": item.text]
                if let channel = item.channel { wire["channel"] = channel }
                if !item.members.isEmpty { wire["members"] = item.members }
                return wire
            },
        ]
        if let goal { input["goal"] = ["title": goal.title, "line": goal.summary] }
        do {
            let raw = try await live.performCanonicalRPCWithStructuredError(
                environmentID: route.transportEnvironmentID, method: "board_action",
                paramsJSON: Self.encodeBoardPayload(["action": ["action": "plan_update", "input": input]], remoteMachine: route.remoteMachine),
                clientRequestID: UUID().uuidString
            )
            let saved = Self.boardResult(raw)["plan"] as? [String: Any]
            // The answer can come back without channel and members, so the document keeps what was sent.
            return ThreadBoardPlanDocument(
                boardID: boardID,
                revision: LiveGoatCoreClientProjections.uint64Value(saved?["revision"]) ?? expectedRevision + 1,
                goal: goal, outcomes: outcomes
            )
        } catch let error as LiveStructuredRPCError where error.reason == "plan_conflict" {
            throw ThreadBoardPlanError.conflict
        }
    }
}

// MARK: - Manage live work (P1-42)

extension LiveThreadBoardService: ThreadBoardLiveWorkControlling {
    public func liveWorkTargets(boardID: String, memberIDs: [String]) async throws -> [ThreadBoardLiveWorkTarget] {
        let live = try await mobileLiveClient(client)
        let route = try Self.boundRoute(live, boardID: boardID)
        var threads = scopeLock.withLock { memberThreadsByBoardID[boardID] ?? [:] }
        if memberIDs.contains(where: { threads[$0] == nil }) {
            let raw = try await live.performCanonicalRPC(
                environmentID: route.transportEnvironmentID, method: "board_action",
                paramsJSON: Self.encodeBoardPayload(
                    ["action": ["action": "members", "input": ["boardId": boardID]]], remoteMachine: route.remoteMachine
                ),
                clientRequestID: UUID().uuidString
            )
            threads = Self.memberThreads(Self.boardResult(raw), boardID: boardID)
            for id in memberIDs where threads[id] == nil { threads.updateValue(nil, forKey: id) }
            scopeLock.withLock { memberThreadsByBoardID[boardID] = threads }
        }
        return memberIDs.compactMap { id in
            guard let known = threads[id], let thread = known else { return nil }
            return Self.liveWorkTarget(live, route: route, memberID: id, thread: thread)
        }
    }

    /// The host names each member's machine. The owner's machine is the board's.
    private static func memberThreads(_ result: [String: Any], boardID: String) -> [String: MemberThread?] {
        let members = (result["members"] as? [[String: Any]]) ?? []
        let ownerKey = boardID.hasPrefix("brd_") ? String(boardID.dropFirst(4)) : boardID
        let boardHost = members.first { $0["threadKey"] as? String == ownerKey }?["hostName"] as? String
        var threads: [String: MemberThread?] = [:]
        for member in members {
            guard let id = member["memberId"] as? String, let key = member["threadKey"] as? String, !key.isEmpty else { continue }
            let host = member["hostName"] as? String
            threads[id] = MemberThread(threadKey: key, isOnBoardMachine: host == nil || host == boardHost)
        }
        return threads
    }

    private static func liveWorkTarget(
        _ live: LiveGoatCoreClient,
        route: LiveBoardEventBroker.BoardRoute,
        memberID: String,
        thread: MemberThread
    ) -> ThreadBoardLiveWorkTarget? {
        let raw = HostScopedThreadID.rawThreadID(from: thread.threadKey)
        let here = HostScopedThreadID.format(environmentID: route.logicalEnvironmentID, threadID: raw)
        // A child on another machine is found where this phone lists it, and only when that is one place.
        let elsewhere = thread.isOnBoardMachine
            ? [] : live.frames.liveThreads().filter { HostScopedThreadID.rawThreadID(from: $0.id) == raw }
        let scoped = elsewhere.count == 1 ? elsewhere[0].id : here
        guard let target = try? live.resolveReadPageTarget(
            threadID: scoped, machineID: elsewhere.count == 1 ? elsewhere[0].machineID : route.logicalEnvironmentID
        ) else { return nil }
        let isKnown = thread.isOnBoardMachine || elsewhere.count == 1
        let run = isKnown ? activeRun(live, target) : nil
        let allowed = run != nil && canOperate(live, transportEnvironmentID: target.transportEnvironmentID)
        return ThreadBoardLiveWorkTarget(
            memberID: memberID,
            environmentID: target.logicalEnvironmentID,
            threadID: target.cacheScopedID,
            activeRunID: run,
            canOpen: isKnown,
            canStop: allowed,
            canForceStop: allowed && target.remoteMachineWire == nil
        )
    }

    private static func activeRun(_ live: LiveGoatCoreClient, _ target: LiveGoatCoreClient.ReadPageTarget) -> String? {
        let runtime = live.frames.botSettings.runtimeStore
        return runtime.activeRunID(
            environmentID: runtime.canonicalEnvironmentID(target.logicalEnvironmentID), rawThreadID: target.wireThreadID
        )
    }

    /// Compared right before the request goes out. The host pins only a force stop to its run.
    private static func requireSameRun(_ live: LiveGoatCoreClient, _ target: ThreadBoardLiveWorkTarget) throws {
        let now = activeRun(live, try live.resolveReadPageTarget(threadID: target.threadID, machineID: target.environmentID))
        guard let now, now == target.activeRunID else { throw ThreadBoardLiveWorkError.runChanged }
    }

    public func stopLiveWork(_ target: ThreadBoardLiveWorkTarget) async throws {
        let live = try await mobileLiveClient(client)
        try Self.requireSameRun(live, target)
        try await live.interruptThreadTurn(environmentID: target.environmentID, threadID: target.threadID)
    }

    public func forceStopLiveWork(_ target: ThreadBoardLiveWorkTarget) async throws -> ThreadForceStopResponse {
        let live = try await mobileLiveClient(client)
        try Self.requireSameRun(live, target)
        return try await live.forceStopThread(threadID: target.threadID, runID: target.activeRunID)
    }
}

extension LiveGoatCoreClient: GoatThreadBoardProviding {
    public func makeThreadBoardService() -> any ThreadBoardServiceProtocol { LiveThreadBoardService(client: self) }
}
extension DeferredLiveGoatCoreClient: GoatThreadBoardProviding {
    func makeThreadBoardService() -> any ThreadBoardServiceProtocol { LiveThreadBoardService(client: self) }
}
extension CutoverGatedGoatCoreClient: GoatThreadBoardProviding {
    public func makeThreadBoardService() -> any ThreadBoardServiceProtocol { LiveThreadBoardService(client: self) }
}
