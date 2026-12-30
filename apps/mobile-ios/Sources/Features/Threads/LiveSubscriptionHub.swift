import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - Rust FleetProjectorHandle Bridge (`crates/goat2-client-ffi/src/fleet_ffi.rs`)

public struct FleetApplyOutcomeSnapshot: Sendable, Equatable {
    public let handled: Bool
    public let suppressed: Bool
    public let changedCount: UInt32
    public let totalMachines: UInt32
    public let filteredJSON: String?

    public static let unhandled = FleetApplyOutcomeSnapshot(
        handled: false, suppressed: false, changedCount: 0, totalMachines: 0, filteredJSON: nil
    )
}

public struct FleetProjectorStatsSnapshot: Sendable, Equatable {
    public let framesIn: UInt64
    public let framesSuppressed: UInt64
    public let machinesTracked: UInt64
    public let dirtyEmitted: UInt64
}

/// Thin Swift facade over Rust `FleetProjectorHandle` (`crates/goat2-client-ffi/src/fleet_ffi.rs`).
/// Filters redundant `fleet_delta` heartbeat frames and prunes unchanged machine entries so
/// multi-machine fleet subscriptions avoid redundant workspace notifications.
public final class RustFleetProjectorBridge: @unchecked Sendable {
    #if canImport(GoatClientCore)
    private let handle: FleetProjectorHandle
    #else
    private let lock = NSLock()
    private var hasSummary = false
    private var trackedHashesByNodeID: [String: String] = [:]
    private var lastSubID: String?
    private var lastAlertCount: UInt64?
    private var framesIn: UInt64 = 0
    private var framesSuppressed: UInt64 = 0
    private var dirtyEmitted: UInt64 = 0
    #endif

    public init() {
        #if canImport(GoatClientCore)
        self.handle = FleetProjectorHandle()
        #endif
    }

    public func applyFrameJSON(_ frameJSON: String) -> FleetApplyOutcomeSnapshot {
        #if canImport(GoatClientCore)
        let outcome = handle.applyFrameJson(frameJson: frameJSON)
        return FleetApplyOutcomeSnapshot(
            handled: outcome.handled,
            suppressed: outcome.suppressed,
            changedCount: outcome.changedCount,
            totalMachines: outcome.totalMachines,
            filteredJSON: outcome.filteredJson
        )
        #else
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(frameJSON) else {
            reset()
            return .unhandled
        }
        guard let type = root["type"] as? String,
              type == "fleet_summary" || type == "fleet_delta" else {
            return .unhandled
        }
        return lock.withLock {
            framesIn &+= 1
            let incomingSubID = root["subId"] as? String
            if let incomingSubID, let prevSubID = lastSubID, incomingSubID != prevSubID {
                hasSummary = false
                trackedHashesByNodeID.removeAll(keepingCapacity: true)
                lastAlertCount = nil
            }
            if let incomingSubID { lastSubID = incomingSubID }
            let incomingAlertCount = LiveGoatCoreClientProjections.uint64Value(root["alertCount"])
            if type == "fleet_summary" {
                let machines = (root["machines"] as? [[String: Any]]) ?? []
                trackedHashesByNodeID.removeAll(keepingCapacity: true)
                for entry in machines {
                    if let (nodeID, sig) = Self.canonicalMachineSignature(entry) {
                        trackedHashesByNodeID[nodeID] = sig
                    }
                }
                hasSummary = true
                lastAlertCount = incomingAlertCount
                dirtyEmitted &+= UInt64(trackedHashesByNodeID.count)
                return FleetApplyOutcomeSnapshot(
                    handled: true, suppressed: false,
                    changedCount: UInt32(trackedHashesByNodeID.count),
                    totalMachines: UInt32(trackedHashesByNodeID.count),
                    filteredJSON: nil
                )
            }

            let updated = (root["updated"] as? [[String: Any]]) ?? []
            let removed = (root["removed"] as? [String]) ?? []
            var removedAny = false
            for nodeID in removed where trackedHashesByNodeID.removeValue(forKey: nodeID) != nil {
                removedAny = true
            }
            var dirtyEntries: [[String: Any]] = []
            for entry in updated {
                guard let (nodeID, sig) = Self.canonicalMachineSignature(entry) else {
                    dirtyEntries.append(entry)
                    continue
                }
                if trackedHashesByNodeID[nodeID] != sig {
                    trackedHashesByNodeID[nodeID] = sig
                    dirtyEntries.append(entry)
                }
            }
            let alertChanged: Bool = {
                guard let incomingAlertCount else { return false }
                let changed = lastAlertCount != incomingAlertCount
                lastAlertCount = incomingAlertCount
                return changed
            }()
            let total = UInt32(trackedHashesByNodeID.count)
            let changedCount = UInt32(dirtyEntries.count) + (removedAny ? UInt32(removed.count) : 0)
            if hasSummary && dirtyEntries.isEmpty && !removedAny && !alertChanged {
                framesSuppressed &+= 1
                return FleetApplyOutcomeSnapshot(
                    handled: true, suppressed: true, changedCount: 0, totalMachines: total, filteredJSON: nil
                )
            }
            dirtyEmitted &+= UInt64(dirtyEntries.count)
            var filteredJSON: String?
            if hasSummary && dirtyEntries.count < updated.count {
                var filteredRoot = root
                filteredRoot["updated"] = dirtyEntries
                filteredJSON = LiveGoatCoreClientProjections.encodeJSON(filteredRoot)
            }
            return FleetApplyOutcomeSnapshot(
                handled: true, suppressed: false, changedCount: changedCount,
                totalMachines: total, filteredJSON: filteredJSON
            )
        }
        #endif
    }

    public func reset() {
        #if canImport(GoatClientCore)
        handle.reset()
        #else
        lock.withLock {
            hasSummary = false
            trackedHashesByNodeID.removeAll()
            lastSubID = nil
            lastAlertCount = nil
        }
        #endif
    }

    public func stats() -> FleetProjectorStatsSnapshot {
        #if canImport(GoatClientCore)
        let s = handle.stats()
        return FleetProjectorStatsSnapshot(
            framesIn: s.framesIn, framesSuppressed: s.framesSuppressed,
            machinesTracked: s.machinesTracked, dirtyEmitted: s.dirtyEmitted
        )
        #else
        return lock.withLock {
            FleetProjectorStatsSnapshot(
                framesIn: framesIn, framesSuppressed: framesSuppressed,
                machinesTracked: UInt64(trackedHashesByNodeID.count), dirtyEmitted: dirtyEmitted
            )
        }
        #endif
    }

    #if !canImport(GoatClientCore)
    private static func canonicalMachineSignature(_ entry: [String: Any]) -> (nodeID: String, signature: String)? {
        guard let machine = entry["machine"] as? [String: Any],
              let nodeID = machine["nodeId"] as? String, !nodeID.isEmpty else { return nil }
        var filtered = entry
        filtered.removeValue(forKey: "lastSeenAt")
        filtered.removeValue(forKey: "readings")
        guard JSONSerialization.isValidJSONObject(filtered),
              let data = try? JSONSerialization.data(withJSONObject: filtered, options: [.sortedKeys]),
              let sig = String(data: data, encoding: .utf8) else { return nil }
        return (nodeID, sig)
    }
    #endif
}

// MARK: - PAR-11 Live Subscriptions Hub & Forwarding Hook

/// Per-`LiveGoatCoreClient` live subscription dispatcher managing `subscribe_*` / `unsubscribe`
/// lifecycles, Rust `FleetProjectorHandle` delta suppression, and inbound frame routing.
final class LiveSubscriptionHub: @unchecked Sendable {
    static let shared = LiveSubscriptionHub()

    struct Entry {
        let clientID: ObjectIdentifier
        weak var client: LiveGoatCoreClient?
        let environmentID: String
        let subID: String
        let acceptedFrameTypes: Set<String>
        /// The socket this subscription was sent on, and the frame that opens it again on the next one.
        var socketID: String?
        let subscribeFrame: String?
        let onFrame: @Sendable (_ environmentID: String, _ frameType: String, _ root: [String: Any], _ rawJSON: String) -> Void
    }

    private final class WeakClientRef {
        weak var client: LiveGoatCoreClient?
        init(_ client: LiveGoatCoreClient) { self.client = client }
    }

    private struct EpochBucket {
        weak var client: LiveGoatCoreClient?
        var byEnv: [String: UInt64]
    }

    private struct FleetProjectorSlot {
        weak var client: LiveGoatCoreClient?
        var socketID: String
        let projector: RustFleetProjectorBridge
    }

    private struct ClientEnvKey: Hashable {
        let clientID: ObjectIdentifier
        let environmentID: String
    }

    private let lock = NSLock()
    private let installLock = NSLock()
    private var hookedClients: [ObjectIdentifier: WeakClientRef] = [:]
    private var entriesBySubID: [String: Entry] = [:]
    private var artifactEpochsByClientAndEnv: [ObjectIdentifier: EpochBucket] = [:]
    private var fleetProjectorsByClientAndEnv: [ClientEnvKey: FleetProjectorSlot] = [:]

    func ensureHookInstalled(for client: LiveGoatCoreClient) {
        let clientID = ObjectIdentifier(client)
        installLock.lock()
        defer { installLock.unlock() }
        let shouldInstall: Bool = lock.withLock {
            for (id, ref) in hookedClients where ref.client == nil { hookedClients.removeValue(forKey: id) }
            for (id, bucket) in artifactEpochsByClientAndEnv where bucket.client == nil {
                artifactEpochsByClientAndEnv.removeValue(forKey: id)
            }
            for (key, slot) in fleetProjectorsByClientAndEnv where slot.client == nil {
                fleetProjectorsByClientAndEnv.removeValue(forKey: key)
            }
            entriesBySubID = entriesBySubID.filter { $0.value.client != nil }
            if let existingRef = hookedClients[clientID], let existing = existingRef.client, existing === client {
                return false
            }
            hookedClients[clientID] = WeakClientRef(client)
            return true
        }
        guard shouldInstall else { return }

        let dispatch: @Sendable (LiveGoatCoreClient, String, String, String, PreParsedJSONObject?) -> Void = { client, envID, socketID, rawJSON, preParsed in
            guard client.isCurrentSocket(environmentID: envID, socketID: socketID) else { return }
            var effectiveJSON = rawJSON
            var root = preParsed?.dict ?? LiveGoatCoreClientProjections.parseJSONObject(rawJSON)
            if let resolvedRoot = root, let frameType = resolvedRoot["type"] as? String {
                if frameType == "host_status", resolvedRoot["subId"] == nil || resolvedRoot["subId"] is String {
                    client.handleProbeHostStatus(environmentID: envID, socketID: socketID, subID: resolvedRoot["subId"] as? String)
                }
                if frameType == "fleet_summary" || frameType == "fleet_delta" {
                    let outcome = LiveSubscriptionHub.shared.filterFleetFrame(
                        for: client, environmentID: envID, socketID: socketID, rawJSON: rawJSON
                    )
                    let hasHomeNodeChange = (frameType == "fleet_delta") && resolvedRoot.keys.contains("homeNodeId")
                    if outcome.handled && outcome.suppressed && !hasHomeNodeChange { return }
                    if outcome.handled, let filtered = outcome.filteredJSON, filtered != rawJSON {
                        effectiveJSON = filtered
                        root = LiveGoatCoreClientProjections.parseJSONObject(filtered) ?? resolvedRoot
                    }
                }
                if let currentRoot = root {
                    Self.forwardStandardExtendedRuntimeFrame(client: client, frameType: frameType, root: currentRoot, environmentID: envID)
                    LiveSubscriptionHub.shared.routeInboundFrame(
                        for: client, environmentID: envID, frameType: frameType, root: currentRoot, rawJSON: effectiveJSON
                    )
                }
            }
            client.frames.handleInboundFrame(
                environmentID: envID,
                socketID: socketID,
                rawJSON: effectiveJSON,
                preParsedRoot: root,
                machineNameLookup: { client.machineDisplayName(for: $0) }
            )
        }

        if let uniFFI = client.bridge as? UniFFINativeClientBridge {
            uniFFI.setParsedInboundFrameHandler { [weak client] envID, socketID, rawJSON, preParsed in
                guard let client else { return }
                dispatch(client, envID, socketID, rawJSON, preParsed)
            }
        } else {
            client.bridge.setInboundFrameHandler { [weak client] envID, socketID, rawJSON in
                guard let client else { return }
                dispatch(client, envID, socketID, rawJSON, nil)
            }
        }
    }

    private func filterFleetFrame(
        for client: LiveGoatCoreClient,
        environmentID: String,
        socketID: String,
        rawJSON: String
    ) -> FleetApplyOutcomeSnapshot {
        let key = ClientEnvKey(clientID: ObjectIdentifier(client), environmentID: environmentID)
        let projector: RustFleetProjectorBridge = lock.withLock {
            if var slot = fleetProjectorsByClientAndEnv[key], slot.client === client {
                if slot.socketID != socketID {
                    slot.socketID = socketID
                    slot.projector.reset()
                    fleetProjectorsByClientAndEnv[key] = slot
                }
                return slot.projector
            }
            let created = RustFleetProjectorBridge()
            fleetProjectorsByClientAndEnv[key] = FleetProjectorSlot(client: client, socketID: socketID, projector: created)
            return created
        }
        return projector.applyFrameJSON(rawJSON)
    }

    private static func forwardStandardExtendedRuntimeFrame(
        client: LiveGoatCoreClient,
        frameType: String,
        root: [String: Any],
        environmentID: String
    ) {
        LiveThreadTurnControlStore.shared.ingest(frameType: frameType, root: root, environmentID: environmentID, client: client)
        switch frameType {
        case "thread_caught_up":
            client.frames.botSettings.runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty,
               let folded = root["foldedTurns"] as? [[String: Any]], !folded.isEmpty {
                let targetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let resolvedEnv = (targetEnv?.isEmpty == false ? targetEnv! : environmentID)
                let scoped = HostScopedThreadID.format(environmentID: resolvedEnv, threadID: rawThreadID)
                client.historyPages.recordFoldedTurns(scopedThreadID: scoped, foldedTurns: folded)
                if let remoteNode = targetEnv, !remoteNode.isEmpty, remoteNode != environmentID {
                    let remoteScoped = HostScopedThreadID.format(
                        environmentID: environmentID,
                        threadID: "goat2-remote:\(remoteNode):\(rawThreadID)"
                    )
                    client.historyPages.recordFoldedTurns(scopedThreadID: remoteScoped, foldedTurns: folded)
                }
            }
        case "item_started", "pull_request_changed", "pull_request_refreshes":
            client.frames.botSettings.runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
        default:
            break
        }
    }

    func register(
        client: LiveGoatCoreClient,
        environmentID: String,
        subID: String,
        acceptedFrameTypes: Set<String>,
        socketID: String? = nil,
        subscribeFrame: String? = nil,
        onFrame: @escaping @Sendable (_ environmentID: String, _ frameType: String, _ root: [String: Any], _ rawJSON: String) -> Void
    ) {
        ensureHookInstalled(for: client)
        let entry = Entry(
            clientID: ObjectIdentifier(client), client: client, environmentID: environmentID,
            subID: subID, acceptedFrameTypes: acceptedFrameTypes, socketID: socketID, subscribeFrame: subscribeFrame, onFrame: onFrame
        )
        lock.withLock { entriesBySubID[subID] = entry }
    }

    @discardableResult
    func unregister(subID: String) -> Entry? {
        lock.withLock { entriesBySubID.removeValue(forKey: subID) }
    }

    /// Opens the machine's live subscriptions again on the socket that replaced theirs. The host dropped them with the old one,
    /// so an open Git or pull request screen would otherwise stop updating.
    func moveSubscriptions(of client: LiveGoatCoreClient, environmentID: String, to socketID: String) {
        let moved: [(subID: String, frame: String)] = lock.withLock {
            entriesBySubID.values.compactMap { entry in
                guard entry.client === client, entry.environmentID == environmentID, let frame = entry.subscribeFrame,
                      entry.socketID != socketID else { return nil }
                entriesBySubID[entry.subID]?.socketID = socketID
                return (entry.subID, frame)
            }
        }
        for item in moved {
            do { try client.bridge.sendRawText(socketID: socketID, text: item.frame) } catch {
                GoatCoreLog.warning("resubscribe failed env=\(environmentID) sub=\(item.subID): \(error)")
                lock.withLock { entriesBySubID[item.subID]?.socketID = nil }
            }
        }
    }

    func bumpArtifactEpoch(for client: LiveGoatCoreClient, environmentID: String) -> UInt64 {
        let clientID = ObjectIdentifier(client)
        return lock.withLock {
            var bucket = (artifactEpochsByClientAndEnv[clientID]?.client === client ? artifactEpochsByClientAndEnv[clientID] : nil)
                ?? EpochBucket(client: client, byEnv: [:])
            let next = (bucket.byEnv[environmentID] ?? 0) &+ 1
            bucket.byEnv[environmentID] = next
            artifactEpochsByClientAndEnv[clientID] = bucket
            return next
        }
    }

    func artifactEpoch(for client: LiveGoatCoreClient, environmentID: String) -> UInt64 {
        let clientID = ObjectIdentifier(client)
        return lock.withLock {
            guard let bucket = artifactEpochsByClientAndEnv[clientID], bucket.client === client else { return 0 }
            return bucket.byEnv[environmentID] ?? 0
        }
    }

    func routeInboundFrame(
        for client: LiveGoatCoreClient,
        environmentID: String,
        frameType: String,
        root: [String: Any],
        rawJSON: String
    ) {
        let clientID = ObjectIdentifier(client)
        if frameType == "artifact_updated" || frameType == "artifact_changed" {
            _ = bumpArtifactEpoch(for: client, environmentID: environmentID)
        }
        let subID = (root["subId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let matching: [Entry] = lock.withLock {
            if !subID.isEmpty {
                guard let exact = entriesBySubID[subID],
                      exact.clientID == clientID, exact.client === client,
                      exact.environmentID == environmentID,
                      exact.acceptedFrameTypes.contains(frameType) else { return [] }
                return [exact]
            }
            return entriesBySubID.values.filter {
                $0.clientID == clientID && $0.client === client &&
                    $0.environmentID == environmentID && $0.acceptedFrameTypes.contains(frameType)
            }
        }
        for entry in matching { entry.onFrame(environmentID, frameType, root, rawJSON) }
    }
}

extension LiveGoatCoreClient {
    /// The thread list opens these again itself, attention from the last event it saw.
    static let resumingSubscriptions: Set<String> = ["subscribe_thread_groups", "subscribe_attention"]

    func openLiveSubscriptionStream<Event: Sendable>(
        environmentID: String,
        subscribeType: String,
        subIDPrefix: String,
        extraFields: [String: Any] = [:],
        acceptedFrameTypes: Set<String>,
        decode: @escaping @Sendable (_ environmentID: String, _ subID: String, _ frameType: String, _ root: [String: Any], _ rawJSON: String) -> Event?
    ) -> AsyncStream<Event> {
        AsyncStream(bufferingPolicy: .bufferingNewest(32)) { continuation in
            guard let socketID = try? self.requireAttachedSocket(for: environmentID) else {
                continuation.finish(); return
            }
            let subID = "\(subIDPrefix)-\(UUID().uuidString.lowercased())"
            var frame = extraFields
            frame["type"] = subscribeType
            frame["subId"] = subID
            let subscribeFrame = LiveGoatCoreClientProjections.encodeJSON(frame)
            LiveSubscriptionHub.shared.register(
                client: self, environmentID: environmentID, subID: subID, acceptedFrameTypes: acceptedFrameTypes,
                socketID: socketID, subscribeFrame: Self.resumingSubscriptions.contains(subscribeType) ? nil : subscribeFrame
            ) { envID, frameType, root, rawJSON in
                if let event = decode(envID, subID, frameType, root, rawJSON) { continuation.yield(event) }
            }
            do {
                try self.bridge.sendRawText(socketID: socketID, text: subscribeFrame)
            } catch {
                LiveSubscriptionHub.shared.unregister(subID: subID)
                continuation.finish()
                return
            }
            continuation.onTermination = { [weak self] _ in
                guard let entry = LiveSubscriptionHub.shared.unregister(subID: subID), let self else { return }
                guard let current = entry.socketID, self.lock.withLock({ self.socketIDByEnv[environmentID] }) == current else { return }
                let unsub: [String: Any] = ["type": "unsubscribe", "subId": subID]
                try? self.bridge.sendRawText(socketID: current, text: LiveGoatCoreClientProjections.encodeJSON(unsub))
            }
        }
    }
}

extension LiveGoatCoreClient: GoatLiveSubscriptionsClientProtocol {
    public func subscribePullRequest(target: GoatPullRequestTarget) -> AsyncStream<LivePullRequestSubscriptionEvent> {
        guard let panel = try? resolvePanelTransport(for: target.environmentId.isEmpty ? nil : target.environmentId),
              let cwd = try? resolvePullRequestCwd(
                  environmentID: panel.logicalEnvironmentID, projectID: target.projectId,
                  threadID: target.threadId, transportEnvironmentID: panel.transportEnvironmentID
              ) else { return AsyncStream { $0.finish() } }
        var extra: [String: Any] = ["cwd": cwd, "pullRequest": pullRequestWireTarget(target)]
        if let tid = target.threadId?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty {
            extra["threadId"] = Self.unwrapWireThreadID(tid)
        }
        if let remote = panel.remoteMachine { extra["machine"] = remote.wireObject }
        return openLiveSubscriptionStream(
            environmentID: panel.transportEnvironmentID, subscribeType: "subscribe_pull_request",
            subIDPrefix: "sub-pr", extraFields: extra, acceptedFrameTypes: ["pull_request_changed"]
        ) { envID, subID, _, root, rawJSON in
            let detailObj = root["detail"] as? [String: Any]
            let summaryObj = (detailObj?["summary"] as? [String: Any]) ?? detailObj
            return LivePullRequestSubscriptionEvent(
                environmentID: envID, subID: subID,
                number: LiveGoatCoreClientProjections.uint64Value(summaryObj?["number"]).map(Int.init),
                state: summaryObj?["state"] as? String, title: summaryObj?["title"] as? String,
                rawDetailJSON: detailObj.map { LiveGoatCoreClientProjections.encodeJSON($0) } ?? rawJSON
            )
        }
    }

    public func subscribePullRequestRefreshes(environmentID: String?) -> AsyncStream<LivePullRequestRefreshEvent> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        return openLiveSubscriptionStream(
            environmentID: envID, subscribeType: "subscribe_pull_request_refreshes",
            subIDPrefix: "sub-pr-refreshes", acceptedFrameTypes: ["pull_request_refreshes"]
        ) { env, subID, _, root, _ in
            LivePullRequestRefreshEvent(environmentID: env, subID: subID, epoch: LiveGoatCoreClientProjections.uint64Value(root["epoch"]) ?? 0)
        }
    }

    public func subscribeVcsBranch(environmentID: String?, cwd: String, threadID: String? = nil) -> AsyncStream<LiveVcsBranchSubscriptionEvent> {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty,
              let panel = try? resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        var extra: [String: Any] = ["cwd": trimmedCwd]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty { extra["threadId"] = HostScopedThreadID.rawThreadID(from: tid) }
        if let remote = panel.remoteMachine { extra["machine"] = remote.wireObject }
        return openLiveSubscriptionStream(
            environmentID: panel.transportEnvironmentID, subscribeType: "subscribe_vcs_branch",
            subIDPrefix: "sub-vcs-branch", extraFields: extra, acceptedFrameTypes: ["vcs_branch_changed"]
        ) { env, subID, _, root, _ in
            LiveVcsBranchSubscriptionEvent(
                environmentID: env, subID: subID, cwd: (root["cwd"] as? String) ?? trimmedCwd,
                refName: root["refName"] as? String, isRepo: (root["isRepo"] as? Bool) ?? true
            )
        }
    }

    public func subscribeVcsStatus(
        environmentID: String?, cwd: String, threadID: String? = nil, includePR: Bool? = nil, includeBranchChanges: Bool? = nil
    ) -> AsyncStream<LiveVcsStatusSubscriptionEvent> {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty,
              let panel = try? resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        var extra: [String: Any] = ["cwd": trimmedCwd]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty { extra["threadId"] = HostScopedThreadID.rawThreadID(from: tid) }
        if let includePR { extra["includePr"] = includePR }
        if let includeBranchChanges { extra["includeBranchChanges"] = includeBranchChanges }
        if let remote = panel.remoteMachine { extra["machine"] = remote.wireObject }
        return openLiveSubscriptionStream(
            environmentID: panel.transportEnvironmentID, subscribeType: "subscribe_vcs_status",
            subIDPrefix: "sub-vcs-status", extraFields: extra, acceptedFrameTypes: ["vcs_status_changed"]
        ) { env, subID, _, root, rawJSON in
            let statusJSON = (root["status"] as? [String: Any]).map { LiveGoatCoreClientProjections.encodeJSON($0) } ?? rawJSON
            return LiveVcsStatusSubscriptionEvent(
                environmentID: env, subID: subID, cwd: (root["cwd"] as? String) ?? trimmedCwd,
                revision: LiveGoatCoreClientProjections.uint64Value(root["revision"]) ?? 0,
                updateKind: root["updateKind"] as? String, rawStatusJSON: statusJSON
            )
        }
    }

    public func subscribeWorkspace(
        environmentID: String?, cwd: String, directories: [String], threadID: String? = nil
    ) -> AsyncStream<LiveWorkspaceSubscriptionEvent> {
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedCwd.isEmpty,
              let panel = try? resolvePanelTransport(for: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        var extra: [String: Any] = ["cwd": trimmedCwd, "directories": directories]
        if let tid = threadID?.trimmingCharacters(in: .whitespacesAndNewlines), !tid.isEmpty { extra["threadId"] = HostScopedThreadID.rawThreadID(from: tid) }
        if let remote = panel.remoteMachine { extra["machine"] = remote.wireObject }
        return openLiveSubscriptionStream(
            environmentID: panel.transportEnvironmentID, subscribeType: "subscribe_workspace",
            subIDPrefix: "sub-ws", extraFields: extra, acceptedFrameTypes: ["workspace_watching", "workspace_changed"]
        ) { env, subID, frameType, root, _ in
            let dirs = (root["directories"] as? [String]) ?? []
            if frameType == "workspace_watching" {
                return .watching(environmentID: env, subID: subID, directories: dirs, failed: (root["failed"] as? [String]) ?? [])
            }
            return .changed(environmentID: env, subID: subID, directories: dirs, overflow: (root["overflow"] as? Bool) ?? false)
        }
    }

    public func subscribeUsage(environmentID: String?) -> AsyncStream<LiveUsageSubscriptionEvent> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        return openLiveSubscriptionStream(
            environmentID: envID, subscribeType: "subscribe_usage", subIDPrefix: "sub-usage", acceptedFrameTypes: ["usage"]
        ) { env, subID, _, root, rawJSON in
            let snapJSON = (root["snapshot"] as? [String: Any]).map { LiveGoatCoreClientProjections.encodeJSON($0) } ?? rawJSON
            return LiveUsageSubscriptionEvent(environmentID: env, subID: subID, rawSnapshotJSON: snapJSON)
        }
    }

    public func subscribeFleetUsage(environmentID: String?) -> AsyncStream<LiveFleetUsageSubscriptionEvent> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        return openLiveSubscriptionStream(
            environmentID: envID, subscribeType: "subscribe_fleet_usage",
            subIDPrefix: "sub-fleet-usage", acceptedFrameTypes: ["fleet_usage", "fleet_usage_delta"]
        ) { env, subID, frameType, root, _ in
            let seq = LiveGoatCoreClientProjections.uint64Value(root["seq"]) ?? 0
            if frameType == "fleet_usage_delta" {
                let updated = (root["updated"] as? [[String: Any]]) ?? []
                let updatedJSON = (try? JSONSerialization.data(withJSONObject: updated, options: [.sortedKeys]))
                    .flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
                return .delta(environmentID: env, subID: subID, seq: seq, rawUpdatedJSON: updatedJSON, removed: (root["removed"] as? [String]) ?? [])
            }
            let machines = (root["machines"] as? [[String: Any]]) ?? []
            let machinesJSON = (try? JSONSerialization.data(withJSONObject: machines, options: [.sortedKeys]))
                .flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
            return .snapshot(environmentID: env, subID: subID, seq: seq, rawMachinesJSON: machinesJSON)
        }
    }

    public func subscribeProjectClones(environmentID: String?) -> AsyncStream<LiveProjectClonesSubscriptionEvent> {
        guard let envID = try? resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil) else {
            return AsyncStream { $0.finish() }
        }
        return openLiveSubscriptionStream(
            environmentID: envID, subscribeType: "subscribe_project_clones",
            subIDPrefix: "sub-clones", acceptedFrameTypes: ["project_clones"]
        ) { env, subID, _, root, _ in
            let clones: [LiveProjectCloneRecord] = ((root["clones"] as? [[String: Any]]) ?? []).compactMap { item in
                guard let id = (item["cloneId"] as? String) ?? (item["id"] as? String), !id.isEmpty else { return nil }
                return LiveProjectCloneRecord(
                    id: id,
                    phase: (item["phase"] as? String) ?? (item["status"] as? String) ?? "running",
                    stage: item["stage"] as? String,
                    remoteURL: (item["remoteUrl"] as? String) ?? (item["repoUrl"] as? String),
                    destinationPath: (item["destinationPath"] as? String) ?? (item["targetPath"] as? String) ?? (item["path"] as? String),
                    error: item["error"] as? String
                )
            }
            return LiveProjectClonesSubscriptionEvent(environmentID: env, subID: subID, clones: clones)
        }
    }
}

extension CutoverGatedGoatCoreClient: GoatLiveSubscriptionsClientProtocol {
    private var liveSub: (any GoatLiveSubscriptionsClientProtocol)? { underlying as? any GoatLiveSubscriptionsClientProtocol }
    public func subscribePullRequest(target: GoatPullRequestTarget) -> AsyncStream<LivePullRequestSubscriptionEvent> { liveSub?.subscribePullRequest(target: target) ?? AsyncStream { $0.finish() } }
    public func subscribePullRequestRefreshes(environmentID: String?) -> AsyncStream<LivePullRequestRefreshEvent> { liveSub?.subscribePullRequestRefreshes(environmentID: environmentID) ?? AsyncStream { $0.finish() } }
    public func subscribeVcsBranch(environmentID: String?, cwd: String, threadID: String?) -> AsyncStream<LiveVcsBranchSubscriptionEvent> { liveSub?.subscribeVcsBranch(environmentID: environmentID, cwd: cwd, threadID: threadID) ?? AsyncStream { $0.finish() } }
    public func subscribeVcsStatus(environmentID: String?, cwd: String, threadID: String?, includePR: Bool?, includeBranchChanges: Bool?) -> AsyncStream<LiveVcsStatusSubscriptionEvent> { liveSub?.subscribeVcsStatus(environmentID: environmentID, cwd: cwd, threadID: threadID, includePR: includePR, includeBranchChanges: includeBranchChanges) ?? AsyncStream { $0.finish() } }
    public func subscribeWorkspace(environmentID: String?, cwd: String, directories: [String], threadID: String?) -> AsyncStream<LiveWorkspaceSubscriptionEvent> { liveSub?.subscribeWorkspace(environmentID: environmentID, cwd: cwd, directories: directories, threadID: threadID) ?? AsyncStream { $0.finish() } }
    public func subscribeUsage(environmentID: String?) -> AsyncStream<LiveUsageSubscriptionEvent> { liveSub?.subscribeUsage(environmentID: environmentID) ?? AsyncStream { $0.finish() } }
    public func subscribeFleetUsage(environmentID: String?) -> AsyncStream<LiveFleetUsageSubscriptionEvent> { liveSub?.subscribeFleetUsage(environmentID: environmentID) ?? AsyncStream { $0.finish() } }
    public func subscribeProjectClones(environmentID: String?) -> AsyncStream<LiveProjectClonesSubscriptionEvent> { liveSub?.subscribeProjectClones(environmentID: environmentID) ?? AsyncStream { $0.finish() } }
}

extension DeferredLiveGoatCoreClient: GoatLiveSubscriptionsClientProtocol {
    private var liveSub: (any GoatLiveSubscriptionsClientProtocol)? { resolveForPenPairing() as? any GoatLiveSubscriptionsClientProtocol }
    func subscribePullRequest(target: GoatPullRequestTarget) -> AsyncStream<LivePullRequestSubscriptionEvent> { liveSub?.subscribePullRequest(target: target) ?? AsyncStream { $0.finish() } }
    func subscribePullRequestRefreshes(environmentID: String?) -> AsyncStream<LivePullRequestRefreshEvent> { liveSub?.subscribePullRequestRefreshes(environmentID: environmentID) ?? AsyncStream { $0.finish() } }
    func subscribeVcsBranch(environmentID: String?, cwd: String, threadID: String?) -> AsyncStream<LiveVcsBranchSubscriptionEvent> { liveSub?.subscribeVcsBranch(environmentID: environmentID, cwd: cwd, threadID: threadID) ?? AsyncStream { $0.finish() } }
    func subscribeVcsStatus(environmentID: String?, cwd: String, threadID: String?, includePR: Bool?, includeBranchChanges: Bool?) -> AsyncStream<LiveVcsStatusSubscriptionEvent> { liveSub?.subscribeVcsStatus(environmentID: environmentID, cwd: cwd, threadID: threadID, includePR: includePR, includeBranchChanges: includeBranchChanges) ?? AsyncStream { $0.finish() } }
    func subscribeWorkspace(environmentID: String?, cwd: String, directories: [String], threadID: String?) -> AsyncStream<LiveWorkspaceSubscriptionEvent> { liveSub?.subscribeWorkspace(environmentID: environmentID, cwd: cwd, directories: directories, threadID: threadID) ?? AsyncStream { $0.finish() } }
    func subscribeUsage(environmentID: String?) -> AsyncStream<LiveUsageSubscriptionEvent> { liveSub?.subscribeUsage(environmentID: environmentID) ?? AsyncStream { $0.finish() } }
    func subscribeFleetUsage(environmentID: String?) -> AsyncStream<LiveFleetUsageSubscriptionEvent> { liveSub?.subscribeFleetUsage(environmentID: environmentID) ?? AsyncStream { $0.finish() } }
    func subscribeProjectClones(environmentID: String?) -> AsyncStream<LiveProjectClonesSubscriptionEvent> { liveSub?.subscribeProjectClones(environmentID: environmentID) ?? AsyncStream { $0.finish() } }
}
