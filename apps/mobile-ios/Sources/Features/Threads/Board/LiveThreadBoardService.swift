import Foundation

/// Live Thread Board transport backed by canonical `board_action` (`BoardWsAction`),
/// `subscribe_board` (`reqId` without `clientRequestId`), `HostFrame::BoardUpdate` push frames,
/// and Rust `BoardProjectorHandle` (`RustThreadBoardProjectorBridge`) with strict per-board host isolation.
public final class LiveThreadBoardService: ThreadBoardServiceProtocol, @unchecked Sendable {
    private let client: any GoatCoreClientProtocol
    private let projector: RustThreadBoardProjectorBridge
    private let scopeLock = NSLock()
    private var scopeByBoardID: [String: ThreadBoardProjectorScope] = [:]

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
                "action": ["action": "members", "input": ["boardId": discoveredBoardID]],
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
                return (projected.snapshot.with(highWaterSeq: hw), boardEpoch, scope)
            } catch {
                GoatCoreLog.warning("BoardProjectorHandle.resetSnapshot failed for \(discoveredBoardID): \(error)")
            }
        }

        // Fallback projection delegating to shared `MobileWireBoardProjector` decoders.
        let members = ((membersObj["members"] as? [[String: Any]]) ?? []).compactMap(MobileWireBoardProjector.decodeMember)
        let membersByID = Dictionary(uniqueKeysWithValues: members.map { ($0.id, $0) })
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
        return (snapshot, boardEpoch, scope)
    }

    public func postMessage(
        boardID: String,
        draft: ThreadBoardPostDraft,
        clientRequestID: String
    ) async throws -> ThreadBoardPost {
        let live = try await mobileLiveClient(client)
        guard let boardRoute = live.frames.botSettings.boardEvents.boardRoute(forBoardID: boardID) else {
            throw GoatCoreError.rpcFailure(message: "Board '\(boardID)' is not bound to an active host; reload the board first.")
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
            throw GoatCoreError.rpcFailure(message: "Board '\(boardID)' is not bound to an active host; reload the board first.")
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
        return live.frames.botSettings.boardEvents.subscribe(environmentID: envID, boardID: boardID)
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

extension LiveGoatCoreClient: GoatThreadBoardProviding {
    public func makeThreadBoardService() -> any ThreadBoardServiceProtocol { LiveThreadBoardService(client: self) }
}
extension DeferredLiveGoatCoreClient: GoatThreadBoardProviding {
    func makeThreadBoardService() -> any ThreadBoardServiceProtocol { LiveThreadBoardService(client: self) }
}
extension CutoverGatedGoatCoreClient: GoatThreadBoardProviding {
    public func makeThreadBoardService() -> any ThreadBoardServiceProtocol { LiveThreadBoardService(client: self) }
}
