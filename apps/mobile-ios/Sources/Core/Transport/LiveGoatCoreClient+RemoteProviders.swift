import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - R-19B / R-20A / R-20EF DTOs & Rust FFI Bridge Extension

enum MobileWireCatalogError: Error, Equatable, Sendable {
    case poisoned, payloadTooLarge, missingThreadID
    case invalidJSON(reason: String), invalidInput(field: String, reason: String)
}

enum MobileWireModelSwitchError: Error, Equatable, Sendable {
    case poisoned, payloadTooLarge(maxBytes: UInt64), missingProviderInstanceID, internalError
    case invalidJSON(field: String, reason: String), invalidInput(field: String, reason: String)
    case limitExceeded(field: String, maxItems: UInt64)
}

struct MobileWireCardModelOption: Equatable, Sendable {
    let id: String; let value: String; let isBool: Bool
}

struct MobileWireResolvedCardMetadata: Equatable, Sendable {
    let nodeID: String; let rawThreadID: String; let title: String?
    let machineDisplayName: String?; let projectID: String?; let parentThreadID: String?
    let workspaceCwd: String?; let workspaceRoot: String?; let worktreePath: String?
    let branch: String?; let providerInstanceID: String?; let modelID: String?
    let modelOptions: [MobileWireCardModelOption]; let interactionMode: String?
    let runtimeMode: String?; let isRelayed: Bool; let isSynthetic: Bool
    let transportEnvironmentID: String; let appliedSeq: UInt64?; let cardSeq: UInt64; let updatedAtMs: Int64
}

struct MobileWireHydratedThreadMetadata: Equatable, Sendable {
    let machineNodeID: String?; let machineDisplayName: String?; let rawThreadID: String
    let title: String?; let projectID: String?; let parentThreadID: String?
    let workspaceCwd: String?; let workspaceRoot: String?; let worktreePath: String?
    let branch: String?; let providerInstanceID: String?; let modelID: String?
    let modelOptions: [MobileWireCardModelOption]; let interactionMode: String?
    let runtimeMode: String?; let titleSeq: UInt64?; let engineSeq: UInt64?
    let modeSeq: UInt64?; let workspaceSeq: UInt64?; let highestLineSeq: UInt64?
    let hydratedFromReadPage: Bool; let hasAuthoritativeCard: Bool
}

enum MobileWireRemoteSubscriptionTopic: String, CaseIterable, Equatable, Sendable {
    case providers, settings, artifacts, memory, projects
    var frameType: String { "subscribe_\(rawValue)" }
    var shortTag: String {
        switch self { case .providers: "prov"; case .settings: "set"; case .artifacts: "art"; case .memory: "mem"; case .projects: "proj" }
    }
}

enum MobileWireRemotePeerReachability: Equatable, Sendable { case unknown, reachable, unreachable, offline }
enum MobileWireRemoteSubscriptionTransportMode: Equatable, Sendable { case hubRelayed, pairedPhoneOneHop }
enum MobileWireRemoteSubscriptionSkipReason: Equatable, Sendable {
    case selfMachine, disabled, notReachable, capabilityUnsupported
    case phoneOneHopRequired, invalidNodeID, conflatedPenNodeID, invalidDisplayName
}

struct MobileWireRemoteSubscriptionCapabilities: Equatable, Sendable {
    var remoteSettings: Bool = false; var remoteArtifacts: Bool = false
    var remoteMemory: Bool = false; var remoteProjects: Bool = false
}

struct MobileWireRemoteFleetPeer: Equatable, Sendable {
    let nodeID: String; let displayName: String; let enabled: Bool
    let reachability: MobileWireRemotePeerReachability; let isHub: Bool
}

struct MobileWireActiveRemoteSubscription: Equatable, Sendable {
    let nodeID: String; let topic: MobileWireRemoteSubscriptionTopic; let subID: String
}

struct MobileWirePlannedRemoteSubscriptionFrame: Equatable, Sendable {
    let nodeID: String; let displayName: String; let topic: MobileWireRemoteSubscriptionTopic
    let frameType: String; let subID: String; let wireJSON: String
}

struct MobileWirePlannedRemoteUnsubscribeFrame: Equatable, Sendable {
    let nodeID: String; let topic: MobileWireRemoteSubscriptionTopic; let subID: String; let wireJSON: String
}

struct MobileWireSkippedRemoteSubscription: Equatable, Sendable {
    let nodeID: String; let topic: MobileWireRemoteSubscriptionTopic?; let reason: MobileWireRemoteSubscriptionSkipReason
}

struct MobileWireRemoteSubscriptionPlan: Equatable, Sendable {
    let subscribe: [MobileWirePlannedRemoteSubscriptionFrame]
    let unsubscribe: [MobileWirePlannedRemoteUnsubscribeFrame]
    let skipped: [MobileWireSkippedRemoteSubscription]
}

enum MobileWireModelSwitchKind: Equatable, Sendable { case initial, sameProvider, crossProvider }

struct MobileWireModelSwitchPlan: Equatable, Sendable {
    let targetModelID: String; let resolvedProviderInstanceID: String
    let priorProviderInstanceID: String?; let preservedPriorProviderInstanceID: Bool
    let switchKind: MobileWireModelSwitchKind; let commandType: String
    let requiresHandoff: Bool; let modelSelectionJSON: String; let strippedOptionIDs: [String]
}

enum MobileWireUsagePeerCollapseScope: Equatable, Sendable { case fleet, selected, singlePeer(nodeID: String) }

struct MobileWireUsagePeerLimitCard: Equatable, Sendable {
    let peerID: String; let name: String; let viaEnvironmentID: String
    let online: Bool; let stale: Bool; let hasReading: Bool
    init(peerID: String, name: String, viaEnvironmentID: String = "", online: Bool, stale: Bool = false, hasReading: Bool) {
        self.peerID = peerID; self.name = name; self.viaEnvironmentID = viaEnvironmentID
        self.online = online; self.stale = stale; self.hasReading = hasReading
    }
}

struct MobileWireUsagePeerCollapseResult: Equatable, Sendable {
    let visiblePeers: [MobileWireUsagePeerLimitCard]; let collapsedEmptyPeers: [MobileWireUsagePeerLimitCard]
    let collapsedCount: Int; let collapsedOnlineCount: Int; let collapsedOfflineCount: Int
    let summaryLocalized: String; let detailLocalized: String; let singlePeerEmptyLabel: String?
}

struct MobileWireDeferredTurnRange: Equatable, Sendable {
    let runID: String; let fromSeq: UInt64; let toSeq: UInt64
    let omittedItems: UInt32; let durationMs: UInt64?; let turnIndex: UInt32?
}

extension MobileWireRoutingBridge {
    // MARK: - R-19B Remote Catalog Lookup, Hydration & Peer Subscriptions

    static func lookupCardMetadata(
        bridge: any NativeClientBridgeProtocol,
        nodeID: String?, rawThreadID: String, transportEnvironmentID: String? = nil, machineNames: [String: String] = [:]
    ) -> MobileWireResolvedCardMetadata? {
        #if canImport(GoatClientCore)
        guard let uniffi = bridge as? UniFFINativeClientBridge else { return nil }
        let namesJSON = machineNames.isEmpty ? nil : LiveGoatCoreClientProjections.encodeJSON(machineNames)
        return (try? GoatClientCore.remoteCatalogLookupCardMetadata(
            indexes: uniffi.cardIndexes, nodeId: nodeID, rawThreadId: rawThreadID,
            transportEnvironmentId: transportEnvironmentID, machineNamesJson: namesJSON
        )).flatMap { $0 }.map(fromFfiResolvedCard)
        #else
        _ = (bridge, nodeID, rawThreadID, transportEnvironmentID, machineNames); return nil
        #endif
    }

    static func parseCardMetadataJSON(
        _ cardJSON: String, fallbackNodeID: String? = nil, transportEnvironmentID: String? = nil,
        cardSeq: UInt64 = 0, updatedAtMs: Int64 = 0, machineNames: [String: String] = [:]
    ) throws -> MobileWireResolvedCardMetadata? {
        #if canImport(GoatClientCore)
        do {
            let namesJSON = machineNames.isEmpty ? nil : LiveGoatCoreClientProjections.encodeJSON(machineNames)
            return try GoatClientCore.remoteCatalogParseCardMetadataJson(
                cardJson: cardJSON, fallbackNodeId: fallbackNodeID, transportEnvironmentId: transportEnvironmentID,
                cardSeq: cardSeq, updatedAtMs: updatedAtMs, machineNamesJson: namesJSON
            ).map(fromFfiResolvedCard)
        } catch let err as FfiRemoteCatalogError { throw mapCatalogError(err) }
        #else
        guard let obj = LiveGoatCoreClientProjections.parseJSONObject(cardJSON),
              let rawID = (obj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !rawID.isEmpty else { return nil }
        let remote = obj["machine"] as? [String: Any], parsedRemote = parseRemoteThreadID(rawID)
        let tid = parsedRemote?.rawThreadID ?? rawID
        guard let node = (remote?["nodeId"] as? String) ?? parsedRemote?.nodeID ?? fallbackNodeID ?? transportEnvironmentID else { return nil }
        let tEnv = transportEnvironmentID ?? node, ws = obj["workspace"] as? [String: Any], eng = obj["engine"] as? [String: Any], sel = eng?["modelSelection"] as? [String: Any]
        return MobileWireResolvedCardMetadata(
            nodeID: node, rawThreadID: tid, title: obj["title"] as? String,
            machineDisplayName: (remote?["name"] as? String) ?? machineNames[node],
            projectID: obj["projectId"] as? String, parentThreadID: (obj["parent"] as? [String: Any])?["threadId"] as? String,
            workspaceCwd: (obj["effectiveCwd"] as? String) ?? (ws?["worktreePath"] as? String) ?? (ws?["root"] as? String) ?? (eng?["cwd"] as? String),
            workspaceRoot: ws?["root"] as? String, worktreePath: ws?["worktreePath"] as? String, branch: ws?["branch"] as? String,
            providerInstanceID: (eng?["providerInstanceId"] as? String) ?? (sel?["instanceId"] as? String),
            modelID: sel?["model"] as? String, modelOptions: parseFallbackOptions(sel?["options"]),
            interactionMode: (obj["interactionMode"] as? String) ?? (eng?["interactionMode"] as? String),
            runtimeMode: eng?["runtimeMode"] as? String, isRelayed: remote != nil || tEnv != node, isSynthetic: false,
            transportEnvironmentID: tEnv, appliedSeq: LiveGoatCoreClientProjections.uint64Value(obj["appliedSeq"]), cardSeq: cardSeq, updatedAtMs: updatedAtMs
        )
        #endif
    }

    static func hydrateReadPage(
        readPageJSON: String, requestedNodeID: String?, requestedThreadID: String,
        bridge: (any NativeClientBridgeProtocol)? = nil, transportEnvironmentID: String? = nil,
        machineNames: [String: String] = [:], updatedAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) throws -> MobileWireHydratedThreadMetadata {
        #if canImport(GoatClientCore)
        do {
            let namesJSON = machineNames.isEmpty ? nil : LiveGoatCoreClientProjections.encodeJSON(machineNames)
            if let uniffi = bridge as? UniFFINativeClientBridge {
                return fromFfiHydrated(try GoatClientCore.remoteCatalogHydrateReadPageIntoIndexes(
                    indexes: uniffi.cardIndexes, readPageJson: readPageJSON, requestedNodeId: requestedNodeID,
                    requestedThreadId: requestedThreadID, transportEnvironmentId: transportEnvironmentID,
                    machineNamesJson: namesJSON, updatedAtMs: updatedAtMs
                ))
            }
            return fromFfiHydrated(try GoatClientCore.remoteCatalogHydrateReadPage(
                readPageJson: readPageJSON, requestedNodeId: requestedNodeID, requestedThreadId: requestedThreadID,
                existingCard: nil, machineNamesJson: namesJSON
            ))
        } catch let err as FfiRemoteCatalogError { throw mapCatalogError(err) }
        #else
        _ = (bridge, transportEnvironmentID, updatedAtMs)
        return try fallbackHydrateReadPage(readPageJSON: readPageJSON, requestedNodeID: requestedNodeID, requestedThreadID: requestedThreadID, machineNames: machineNames)
        #endif
    }

    static func mergeHydratedMetadata(current: MobileWireHydratedThreadMetadata, incoming: MobileWireHydratedThreadMetadata) -> MobileWireHydratedThreadMetadata {
        #if canImport(GoatClientCore)
        return fromFfiHydrated(GoatClientCore.remoteCatalogMergeHydratedMetadata(current: toFfiHydrated(current), incoming: toFfiHydrated(incoming)))
        #else
        func maxOptSeq(_ a: UInt64?, _ b: UInt64?) -> UInt64? {
            switch (a, b) { case let (x?, y?): max(x, y); case (let x?, nil): x; case (nil, let y?): y; case (nil, nil): nil }
        }
        let pickT = incoming.title != nil && ((incoming.titleSeq ?? 0) > (current.titleSeq ?? 0) || current.title == nil)
        let engNewer = (incoming.engineSeq ?? 0) > (current.engineSeq ?? 0)
        let pickProv = engNewer ? (incoming.providerInstanceID ?? current.providerInstanceID) : (current.providerInstanceID ?? incoming.providerInstanceID)
        let pickModel = engNewer ? (incoming.modelID ?? current.modelID) : (current.modelID ?? incoming.modelID)
        let pickOpts = (engNewer && (incoming.modelID != nil || incoming.providerInstanceID != nil)) ? incoming.modelOptions
            : (current.modelOptions.isEmpty ? incoming.modelOptions : current.modelOptions)
        let modeNewer = (incoming.modeSeq ?? 0) > (current.modeSeq ?? 0)
        let pickIMode = modeNewer ? (incoming.interactionMode ?? current.interactionMode) : (current.interactionMode ?? incoming.interactionMode)
        let pickRMode = modeNewer ? (incoming.runtimeMode ?? current.runtimeMode) : (current.runtimeMode ?? incoming.runtimeMode)
        let pickW = (incoming.workspaceCwd != nil || incoming.workspaceRoot != nil) && ((incoming.workspaceSeq ?? 0) > (current.workspaceSeq ?? 0) || current.workspaceCwd == nil)
        return MobileWireHydratedThreadMetadata(
            machineNodeID: current.machineNodeID ?? incoming.machineNodeID, machineDisplayName: current.machineDisplayName ?? incoming.machineDisplayName,
            rawThreadID: current.rawThreadID.isEmpty ? incoming.rawThreadID : current.rawThreadID,
            title: pickT ? incoming.title : current.title, projectID: current.projectID ?? incoming.projectID, parentThreadID: current.parentThreadID ?? incoming.parentThreadID,
            workspaceCwd: pickW ? incoming.workspaceCwd : current.workspaceCwd, workspaceRoot: pickW ? incoming.workspaceRoot : current.workspaceRoot,
            worktreePath: pickW ? incoming.worktreePath : current.worktreePath, branch: pickW ? (incoming.branch ?? current.branch) : (current.branch ?? incoming.branch),
            providerInstanceID: pickProv, modelID: pickModel, modelOptions: pickOpts, interactionMode: pickIMode, runtimeMode: pickRMode,
            titleSeq: maxOptSeq(current.titleSeq, incoming.titleSeq), engineSeq: maxOptSeq(current.engineSeq, incoming.engineSeq),
            modeSeq: maxOptSeq(current.modeSeq, incoming.modeSeq), workspaceSeq: maxOptSeq(current.workspaceSeq, incoming.workspaceSeq),
            highestLineSeq: maxOptSeq(current.highestLineSeq, incoming.highestLineSeq),
            hydratedFromReadPage: current.hydratedFromReadPage || incoming.hydratedFromReadPage, hasAuthoritativeCard: current.hasAuthoritativeCard || incoming.hasAuthoritativeCard
        )
        #endif
    }

    static func parseRemoteSubscriptionCapabilities(fromHostStatusJSON hostStatusJSON: String) throws -> MobileWireRemoteSubscriptionCapabilities {
        #if canImport(GoatClientCore)
        do {
            let c = try GoatClientCore.remoteCatalogParseHostStatusCapabilities(hostStatusJson: hostStatusJSON)
            return MobileWireRemoteSubscriptionCapabilities(remoteSettings: c.remoteSettings, remoteArtifacts: c.remoteArtifacts, remoteMemory: c.remoteMemory, remoteProjects: c.remoteProjects)
        } catch let err as FfiRemoteCatalogError { throw mapCatalogError(err) }
        #else
        guard let obj = LiveGoatCoreClientProjections.parseJSONObject(hostStatusJSON) else { throw MobileWireCatalogError.invalidJSON(reason: "malformed host_status JSON") }
        return MobileWireRemoteSubscriptionCapabilities(
            remoteSettings: exactJSONBool(obj["remoteSettings"]) == true, remoteArtifacts: exactJSONBool(obj["remoteArtifacts"]) == true,
            remoteMemory: exactJSONBool(obj["remoteMemory"]) == true, remoteProjects: exactJSONBool(obj["remoteProjects"]) == true
        )
        #endif
    }

    static func planPeerSubscriptions(
        transportEnvironmentID: String, peers: [MobileWireRemoteFleetPeer],
        capabilities: MobileWireRemoteSubscriptionCapabilities, requestedTopics: [MobileWireRemoteSubscriptionTopic],
        activeSubscriptions: [MobileWireActiveRemoteSubscription], transportMode: MobileWireRemoteSubscriptionTransportMode
    ) throws -> MobileWireRemoteSubscriptionPlan {
        #if canImport(GoatClientCore)
        do {
            let plan = try GoatClientCore.remoteCatalogPlanPeerSubscriptions(
                transportEnvironmentId: transportEnvironmentID,
                peers: peers.map { FfiRemoteFleetPeerInput(nodeId: $0.nodeID, displayName: $0.displayName, enabled: $0.enabled, reachability: toFfiReachability($0.reachability), isHub: $0.isHub) },
                capabilities: FfiRemoteSubscriptionCapabilities(remoteSettings: capabilities.remoteSettings, remoteArtifacts: capabilities.remoteArtifacts, remoteMemory: capabilities.remoteMemory, remoteProjects: capabilities.remoteProjects),
                requestedTopics: requestedTopics.map(toFfiTopic),
                activeSubscriptions: activeSubscriptions.map { FfiActiveRemoteSubscription(nodeId: $0.nodeID, topic: toFfiTopic($0.topic), subId: $0.subID) },
                transportMode: transportMode == .hubRelayed ? .hubRelayed : .pairedPhoneOneHop
            )
            return MobileWireRemoteSubscriptionPlan(
                subscribe: plan.subscribe.map { .init(nodeID: $0.nodeId, displayName: $0.displayName, topic: fromFfiTopic($0.topic), frameType: $0.frameType, subID: $0.subId, wireJSON: $0.wireJson) },
                unsubscribe: plan.unsubscribe.map { .init(nodeID: $0.nodeId, topic: fromFfiTopic($0.topic), subID: $0.subId, wireJSON: $0.wireJson) },
                skipped: plan.skipped.map { .init(nodeID: $0.nodeId, topic: $0.topic.map(fromFfiTopic), reason: fromFfiSkipReason($0.reason)) }
            )
        } catch let err as FfiRemoteCatalogError { throw mapCatalogError(err) }
        #else
        let transportEnv = transportEnvironmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isValidHostEnvironmentID(transportEnv) else {
            throw MobileWireCatalogError.invalidInput(field: "transport_environment_id", reason: isValidPenNodeID(transportEnv) ? "conflated pen node id" : "invalid host environment id")
        }
        let topics: [MobileWireRemoteSubscriptionTopic] = requestedTopics.isEmpty ? MobileWireRemoteSubscriptionTopic.allCases : {
            var seen = Set<MobileWireRemoteSubscriptionTopic>(); return requestedTopics.filter { seen.insert($0).inserted }
        }()
        var sub: [MobileWirePlannedRemoteSubscriptionFrame] = [], unsub: [MobileWirePlannedRemoteUnsubscribeFrame] = [], skip: [MobileWireSkippedRemoteSubscription] = []
        let activeKeys = Set(activeSubscriptions.map { "\($0.nodeID)::\($0.topic.rawValue)" })
        var desiredKeys = Set<String>()
        for peer in peers {
            let node = peer.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
            if isValidPenNodeID(node) { skip.append(.init(nodeID: node, topic: nil, reason: .conflatedPenNodeID)); continue }
            guard isValidHostEnvironmentID(node) else { skip.append(.init(nodeID: node, topic: nil, reason: .invalidNodeID)); continue }
            if node == transportEnv { skip.append(.init(nodeID: node, topic: nil, reason: .selfMachine)); continue }
            if !peer.enabled { skip.append(.init(nodeID: node, topic: nil, reason: .disabled)); continue }
            if peer.reachability != .reachable { skip.append(.init(nodeID: node, topic: nil, reason: .notReachable)); continue }
            guard let cleanName = cleanWireMachineName(peer.displayName, fallback: node) else {
                skip.append(.init(nodeID: node, topic: nil, reason: .invalidDisplayName)); continue
            }
            for topic in topics {
                if transportMode == .pairedPhoneOneHop { skip.append(.init(nodeID: node, topic: topic, reason: .phoneOneHopRequired)); continue }
                let ok = switch topic { case .providers, .settings: capabilities.remoteSettings; case .artifacts: capabilities.remoteArtifacts; case .memory: capabilities.remoteMemory; case .projects: capabilities.remoteProjects }
                if !ok { skip.append(.init(nodeID: node, topic: topic, reason: .capabilityUnsupported)); continue }
                let key = "\(node)::\(topic.rawValue)"; desiredKeys.insert(key)
                if !activeKeys.contains(key) {
                    let subID = "rsub:\(topic.shortTag):\(node)"
                    let wire = LiveGoatCoreClientProjections.encodeJSON(["type": topic.frameType, "subId": subID, "machine": ["nodeId": node, "name": cleanName]])
                    sub.append(.init(nodeID: node, displayName: cleanName, topic: topic, frameType: topic.frameType, subID: subID, wireJSON: wire))
                }
            }
        }
        for act in activeSubscriptions where !desiredKeys.contains("\(act.nodeID)::\(act.topic.rawValue)") {
            unsub.append(.init(nodeID: act.nodeID, topic: act.topic, subID: act.subID, wireJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "unsubscribe", "subId": act.subID])))
        }
        return MobileWireRemoteSubscriptionPlan(subscribe: sub, unsubscribe: unsub, skipped: skip)
        #endif
    }

    static func planDirectPeerSubscriptions(
        peerNodeID: String, displayName: String, requestedTopics: [MobileWireRemoteSubscriptionTopic]
    ) throws -> [MobileWirePlannedRemoteSubscriptionFrame] {
        #if canImport(GoatClientCore)
        do {
            return try GoatClientCore.remoteCatalogPlanDirectPeerSubscriptions(
                peerNodeId: peerNodeID, displayName: displayName, requestedTopics: requestedTopics.map(toFfiTopic)
            ).map { .init(nodeID: $0.nodeId, displayName: $0.displayName, topic: fromFfiTopic($0.topic), frameType: $0.frameType, subID: $0.subId, wireJSON: $0.wireJson) }
        } catch let err as FfiRemoteCatalogError { throw mapCatalogError(err) }
        #else
        let node = peerNodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isValidHostEnvironmentID(node) else {
            throw MobileWireCatalogError.invalidInput(field: "peer_node_id", reason: isValidPenNodeID(node) ? "conflated pen node id" : "invalid host environment id")
        }
        guard let cleanName = cleanWireMachineName(displayName, fallback: node) else {
            throw MobileWireCatalogError.invalidInput(field: "display_name", reason: "invalid machine display name")
        }
        let topics: [MobileWireRemoteSubscriptionTopic] = requestedTopics.isEmpty ? MobileWireRemoteSubscriptionTopic.allCases : {
            var seen = Set<MobileWireRemoteSubscriptionTopic>(); return requestedTopics.filter { seen.insert($0).inserted }
        }()
        return topics.map { topic in
            let subID = "rsub:\(topic.shortTag):\(node)"
            return .init(nodeID: node, displayName: cleanName, topic: topic, frameType: topic.frameType,
                         subID: subID, wireJSON: LiveGoatCoreClientProjections.encodeJSON(["type": topic.frameType, "subId": subID]))
        }
        #endif
    }

    // MARK: - R-20A ModelSwitch Plan & Sanitizer + R-20EF Usage Collapse & Deferred Turn Ranges

    static func planModelSwitch(
        targetModelID: String, targetProviderInstanceID: String?, priorProviderInstanceID: String?,
        requestedOptionsJSON: String? = nil, optionDescriptorsJSON: String? = nil
    ) throws -> MobileWireModelSwitchPlan {
        #if canImport(GoatClientCore)
        do {
            let p = try GoatClientCore.modelSwitchPlan(
                targetModelId: targetModelID, targetProviderInstanceId: targetProviderInstanceID,
                priorProviderInstanceId: priorProviderInstanceID, requestedOptionsJson: requestedOptionsJSON,
                optionDescriptorsJson: optionDescriptorsJSON
            )
            let kind: MobileWireModelSwitchKind = switch p.switchKind { case .initial: .initial; case .sameProvider: .sameProvider; case .crossProvider: .crossProvider }
            return MobileWireModelSwitchPlan(
                targetModelID: p.targetModelId, resolvedProviderInstanceID: p.resolvedProviderInstanceId,
                priorProviderInstanceID: p.priorProviderInstanceId, preservedPriorProviderInstanceID: p.preservedPriorProviderInstanceId,
                switchKind: kind, commandType: p.commandType, requiresHandoff: p.requiresHandoff,
                modelSelectionJSON: p.modelSelectionJson, strippedOptionIDs: p.strippedOptionIds
            )
        } catch let err as FfiThreadControlError { throw mapThreadControlError(err) }
        #else
        let model = targetModelID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !model.isEmpty else { throw MobileWireModelSwitchError.invalidInput(field: "target_model_id", reason: "empty") }
        let realProvider: (String?) -> String? = { raw in
            guard let t = raw?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue, t.lowercased() != "default" else { return nil }
            return t
        }
        let targetProv = realProvider(targetProviderInstanceID), priorProv = realProvider(priorProviderInstanceID)
        guard let resolved = targetProv ?? priorProv else { throw MobileWireModelSwitchError.missingProviderInstanceID }
        let kind: MobileWireModelSwitchKind = priorProv == nil ? .initial : (priorProv == resolved ? .sameProvider : .crossProvider)
        let (kept, stripped) = fallbackSanitizeOptions(requestedJSON: requestedOptionsJSON, descriptorsJSON: optionDescriptorsJSON, isCrossProvider: kind == .crossProvider)
        var sel: [String: Any] = ["instanceId": resolved, "model": model]
        if !kept.isEmpty { sel["options"] = kept }
        return MobileWireModelSwitchPlan(
            targetModelID: model, resolvedProviderInstanceID: resolved, priorProviderInstanceID: priorProv,
            preservedPriorProviderInstanceID: (targetProv == nil && priorProv != nil), switchKind: kind,
            commandType: kind == .crossProvider ? "provider.switch" : "thread.model-selection.set", requiresHandoff: kind == .crossProvider,
            modelSelectionJSON: LiveGoatCoreClientProjections.encodeJSON(sel), strippedOptionIDs: stripped
        )
        #endif
    }

    static func sanitizeModelOptionsJSON(
        targetModelID: String, targetProviderInstanceID: String?, priorProviderInstanceID: String?,
        requestedOptionsJSON: String? = nil, optionDescriptorsJSON: String? = nil
    ) throws -> String {
        #if canImport(GoatClientCore)
        do {
            return try GoatClientCore.sanitizeModelOptions(
                targetModelId: targetModelID, targetProviderInstanceId: targetProviderInstanceID,
                priorProviderInstanceId: priorProviderInstanceID, requestedOptionsJson: requestedOptionsJSON,
                optionDescriptorsJson: optionDescriptorsJSON
            )
        } catch let err as FfiThreadControlError { throw mapThreadControlError(err) }
        #else
        return try planModelSwitch(targetModelID: targetModelID, targetProviderInstanceID: targetProviderInstanceID,
                                   priorProviderInstanceID: priorProviderInstanceID, requestedOptionsJSON: requestedOptionsJSON,
                                   optionDescriptorsJSON: optionDescriptorsJSON).modelSelectionJSON
        #endif
    }

    static func collapseUsageLimitPeers(
        peers: [MobileWireUsagePeerLimitCard], scope: MobileWireUsagePeerCollapseScope, localeTag: String? = nil
    ) -> MobileWireUsagePeerCollapseResult {
        #if canImport(GoatClientCore)
        let ffiPeers = peers.map { FfiUsagePeerLimitCard(nodeId: $0.peerID, name: $0.name, viaEnvironmentId: $0.viaEnvironmentID, online: $0.online, stale: $0.stale, hasLimitReadings: $0.hasReading) }
        let ffiScope: FfiUsagePeerCollapseScope = switch scope { case .fleet: .allEnvironments; case .selected: .selectedEnvironments; case .singlePeer(let id): .singlePeer(nodeId: id) }
        let r = GoatClientCore.usageCollapseLimitPeers(peers: ffiPeers, scope: ffiScope, localeTag: localeTag)
        let mapCard: (FfiUsagePeerLimitCard) -> MobileWireUsagePeerLimitCard = { .init(peerID: $0.nodeId, name: $0.name, viaEnvironmentID: $0.viaEnvironmentId, online: $0.online, stale: $0.stale, hasReading: $0.hasLimitReadings) }
        return MobileWireUsagePeerCollapseResult(
            visiblePeers: r.visiblePeers.map(mapCard), collapsedEmptyPeers: r.collapsedEmptyPeers.map(mapCard),
            collapsedCount: Int(r.collapsedCount), collapsedOnlineCount: Int(r.collapsedOnlineCount), collapsedOfflineCount: Int(r.collapsedOfflineCount),
            summaryLocalized: r.summaryLocalized, detailLocalized: r.detailLocalized, singlePeerEmptyLabel: r.singlePeerEmptyLabel
        )
        #else
        if case .singlePeer(let id) = scope, let only = peers.first(where: { $0.peerID == id }), !only.hasReading {
            let label = localeTag?.lowercased().hasPrefix("ko") == true ? "사용량 정보 없음" : "No reading"
            return MobileWireUsagePeerCollapseResult(visiblePeers: [only], collapsedEmptyPeers: [], collapsedCount: 0, collapsedOnlineCount: 0, collapsedOfflineCount: 0, summaryLocalized: "", detailLocalized: "", singlePeerEmptyLabel: label)
        }
        let visible = peers.filter(\.hasReading), collapsed = peers.filter { !$0.hasReading }
        let online = collapsed.filter(\.online).count, offline = collapsed.count - online
        let summary = collapsed.isEmpty ? "" : (localeTag?.lowercased().hasPrefix("ko") == true ? "표시할 사용량이 없는 기기 \(collapsed.count)대" : "\(collapsed.count) machines with no reading")
        return MobileWireUsagePeerCollapseResult(visiblePeers: visible, collapsedEmptyPeers: collapsed, collapsedCount: collapsed.count, collapsedOnlineCount: online, collapsedOfflineCount: offline, summaryLocalized: summary, detailLocalized: summary, singlePeerEmptyLabel: nil)
        #endif
    }

    static func parseFoldedTurnRangesJSON(_ pageJSON: String) throws -> [MobileWireDeferredTurnRange] {
        #if canImport(GoatClientCore)
        do {
            return try GoatClientCore.deferredParseFoldedTurnRangesJson(pageJson: pageJSON).map {
                MobileWireDeferredTurnRange(runID: $0.runId, fromSeq: $0.fromSeq, toSeq: $0.toSeq, omittedItems: $0.omittedItems, durationMs: $0.durationMs, turnIndex: $0.turnIndex)
            }
        } catch let err as FfiUsageOmittedError { throw mapUsageOmittedError(err) }
        #else
        if pageJSON.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return [] }
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON) else { throw MobileWireRoutingError.invalidJSON(reason: "invalid read_page JSON") }
        let pageObj = root["page"] as? [String: Any]
        let list = (root["foldedTurns"] as? [[String: Any]]) ?? (root["folded_turns"] as? [[String: Any]])
            ?? (pageObj?["foldedTurns"] as? [[String: Any]]) ?? (pageObj?["folded_turns"] as? [[String: Any]]) ?? []
        return list.compactMap { item in
            guard let runID = ((item["runId"] as? String) ?? (item["run_id"] as? String))?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue,
                  let from = LiveGoatCoreClientProjections.uint64Value(item["fromSeq"] ?? item["from_seq"]), from >= 1,
                  let to = LiveGoatCoreClientProjections.uint64Value(item["toSeq"] ?? item["to_seq"]), to >= from else { return nil }
            let omitted = LiveGoatCoreClientProjections.uint64Value(item["omittedItems"] ?? item["omitted_items"]).flatMap(UInt32.init(exactly:)) ?? 0
            let turnIdx = LiveGoatCoreClientProjections.uint64Value(item["turnIndex"] ?? item["turn_index"]).flatMap(UInt32.init(exactly:))
            return MobileWireDeferredTurnRange(
                runID: runID, fromSeq: from, toSeq: to, omittedItems: omitted,
                durationMs: LiveGoatCoreClientProjections.uint64Value(item["durationMs"] ?? item["duration_ms"]), turnIndex: turnIdx
            )
        }
        #endif
    }

    #if canImport(GoatClientCore)
    private static func fromFfiResolvedCard(_ c: FfiResolvedCardMetadata) -> MobileWireResolvedCardMetadata {
        .init(nodeID: c.nodeId, rawThreadID: c.rawThreadId, title: c.title, machineDisplayName: c.machineDisplayName, projectID: c.projectId, parentThreadID: c.parentThreadId, workspaceCwd: c.workspaceCwd, workspaceRoot: c.workspaceRoot, worktreePath: c.worktreePath, branch: c.branch, providerInstanceID: c.providerInstanceId, modelID: c.modelId, modelOptions: c.modelOptions.map { .init(id: $0.id, value: $0.value, isBool: $0.isBool) }, interactionMode: c.interactionMode, runtimeMode: c.runtimeMode, isRelayed: c.isRelayed, isSynthetic: c.isSynthetic, transportEnvironmentID: c.transportEnvironmentId, appliedSeq: c.appliedSeq, cardSeq: c.cardSeq, updatedAtMs: c.updatedAtMs)
    }
    private static func fromFfiHydrated(_ h: FfiHydratedThreadMetadata) -> MobileWireHydratedThreadMetadata {
        .init(machineNodeID: h.machineNodeId, machineDisplayName: h.machineDisplayName, rawThreadID: h.rawThreadId, title: h.title, projectID: h.projectId, parentThreadID: h.parentThreadId, workspaceCwd: h.workspaceCwd, workspaceRoot: h.workspaceRoot, worktreePath: h.worktreePath, branch: h.branch, providerInstanceID: h.providerInstanceId, modelID: h.modelId, modelOptions: h.modelOptions.map { .init(id: $0.id, value: $0.value, isBool: $0.isBool) }, interactionMode: h.interactionMode, runtimeMode: h.runtimeMode, titleSeq: h.titleSeq, engineSeq: h.engineSeq, modeSeq: h.modeSeq, workspaceSeq: h.workspaceSeq, highestLineSeq: h.highestLineSeq, hydratedFromReadPage: h.hydratedFromReadPage, hasAuthoritativeCard: h.hasAuthoritativeCard)
    }
    private static func toFfiHydrated(_ h: MobileWireHydratedThreadMetadata) -> FfiHydratedThreadMetadata {
        FfiHydratedThreadMetadata(machineNodeId: h.machineNodeID, machineDisplayName: h.machineDisplayName, rawThreadId: h.rawThreadID, title: h.title, projectId: h.projectID, parentThreadId: h.parentThreadID, workspaceCwd: h.workspaceCwd, workspaceRoot: h.workspaceRoot, worktreePath: h.worktreePath, branch: h.branch, providerInstanceId: h.providerInstanceID, modelId: h.modelID, modelOptions: h.modelOptions.map { FfiCardModelOption(id: $0.id, value: $0.value, isBool: $0.isBool) }, interactionMode: h.interactionMode, runtimeMode: h.runtimeMode, titleSeq: h.titleSeq, engineSeq: h.engineSeq, modeSeq: h.modeSeq, workspaceSeq: h.workspaceSeq, highestLineSeq: h.highestLineSeq, hydratedFromReadPage: h.hydratedFromReadPage, hasAuthoritativeCard: h.hasAuthoritativeCard)
    }
    private static func toFfiTopic(_ t: MobileWireRemoteSubscriptionTopic) -> FfiRemoteSubscriptionTopic {
        switch t { case .providers: .providers; case .settings: .settings; case .artifacts: .artifacts; case .memory: .memory; case .projects: .projects }
    }
    private static func fromFfiTopic(_ t: FfiRemoteSubscriptionTopic) -> MobileWireRemoteSubscriptionTopic {
        switch t { case .providers: .providers; case .settings: .settings; case .artifacts: .artifacts; case .memory: .memory; case .projects: .projects }
    }
    private static func toFfiReachability(_ r: MobileWireRemotePeerReachability) -> FfiRemotePeerReachability {
        switch r { case .unknown: .unknown; case .reachable: .reachable; case .unreachable: .unreachable; case .offline: .offline }
    }
    private static func fromFfiSkipReason(_ r: FfiRemoteSubscriptionSkipReason) -> MobileWireRemoteSubscriptionSkipReason {
        switch r {
        case .selfMachine: .selfMachine; case .disabled: .disabled; case .notReachable: .notReachable; case .capabilityUnsupported: .capabilityUnsupported
        case .phoneOneHopRequired: .phoneOneHopRequired; case .invalidNodeId: .invalidNodeID; case .conflatedPenNodeId: .conflatedPenNodeID; case .invalidDisplayName: .invalidDisplayName
        }
    }
    private static func mapCatalogError(_ e: FfiRemoteCatalogError) -> MobileWireCatalogError {
        switch e {
        case .Poisoned: .poisoned; case .PayloadTooLarge: .payloadTooLarge; case .MissingThreadId: .missingThreadID
        case .InvalidJson(let r): .invalidJSON(reason: r); case .InvalidInput(let f, let r): .invalidInput(field: f, reason: r)
        }
    }
    private static func mapThreadControlError(_ e: FfiThreadControlError) -> MobileWireModelSwitchError {
        switch e {
        case .Poisoned: .poisoned; case .PayloadTooLarge(let m): .payloadTooLarge(maxBytes: m)
        case .InvalidJson(let f, let r): .invalidJSON(field: f, reason: r); case .InvalidInput(let f, let r): .invalidInput(field: f, reason: r)
        case .MissingProviderInstanceId: .missingProviderInstanceID; case .LimitExceeded(let f, let m): .limitExceeded(field: f, maxItems: m); case .InternalError: .internalError
        }
    }
    private static func mapUsageOmittedError(_ e: FfiUsageOmittedError) -> MobileWireRoutingError {
        switch e {
        case .InvalidJson(let r): .invalidJSON(reason: r)
        case .InvalidInput(let f, let r): .invalidJSON(reason: "\(f): \(r)")
        case .PayloadTooLarge(let m): .invalidJSON(reason: "payload exceeds \(m) bytes")
        case .InternalError: .invalidJSON(reason: "internal error")
        }
    }
    #else
    private static func cleanWireMachineName(_ raw: String, fallback: String) -> String? {
        let t = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.isEmpty { return fallback }
        guard t.utf16.count <= 256, !t.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) || $0.value == 0x2028 || $0.value == 0x2029 }) else { return nil }
        return t
    }
    private static func parseFallbackOptions(_ raw: Any?) -> [MobileWireCardModelOption] {
        ((raw as? [[String: Any]]) ?? []).compactMap { item in
            guard let id = (item["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty, let v = item["value"] else { return nil }
            if let b = exactJSONBool(v) { return .init(id: id, value: b ? "true" : "false", isBool: true) }
            return (v as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue.map { .init(id: id, value: $0, isBool: false) }
        }
    }
    private static func fallbackHydrateReadPage(readPageJSON: String, requestedNodeID: String?, requestedThreadID: String, machineNames: [String: String]) throws -> MobileWireHydratedThreadMetadata {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(readPageJSON) else { throw MobileWireCatalogError.invalidJSON(reason: "expected read_page JSON object") }
        let page = (root["page"] as? [String: Any]) ?? (root["result"] as? [String: Any]) ?? (root["value"] as? [String: Any]) ?? root
        let machine = page["machine"] as? [String: Any], parsedTid = parseRemoteThreadID((page["threadId"] as? String) ?? requestedThreadID)
        let rawTID = parsedTid?.rawThreadID ?? ((page["threadId"] as? String) ?? requestedThreadID)
        guard !rawTID.isEmpty else { throw MobileWireCatalogError.missingThreadID }
        let nodeID = (machine?["nodeId"] as? String) ?? parsedTid?.nodeID ?? requestedNodeID
        let displayName = (machine?["name"] as? String) ?? nodeID.flatMap { machineNames[$0] }
        let lines = ((page["lines"] as? [[String: Any]]) ?? []).sorted { (LiveGoatCoreClientProjections.uint64Value($0["seq"]) ?? 0) < (LiveGoatCoreClientProjections.uint64Value($1["seq"]) ?? 0) }
        var title: String?, projectID: String?, parentID: String?, cwd: String?, wsRoot: String?, wtPath: String?, branch: String?
        var provID: String?, modelID: String?, opts: [MobileWireCardModelOption] = [], iMode: String?, rMode: String?, tSeq: UInt64?, eSeq: UInt64?, mSeq: UInt64?, wSeq: UInt64?, hiSeq: UInt64?
        for line in lines {
            let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) ?? 0
            if seq > 0 { hiSeq = max(hiSeq ?? 0, seq) }
            let type = (line["type"] as? String) ?? ""
            if type == "thread.created" || type == "thread.changed" {
                if let t = (line["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !t.isEmpty { title = t; tSeq = seq }
                if let p = (line["projectId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !p.isEmpty { projectID = p }
                if let par = ((line["parent"] as? [String: Any])?["threadId"] as? String), !par.isEmpty { parentID = par }
                if let ws = line["workspace"] as? [String: Any] {
                    if let r = ws["root"] as? String, !r.isEmpty { wsRoot = r; wSeq = seq }
                    if let wt = ws["worktreePath"] as? String, !wt.isEmpty { wtPath = wt; cwd = wt; wSeq = seq }
                    if let b = ws["branch"] as? String, !b.isEmpty { branch = b }
                    if cwd == nil { cwd = wsRoot }
                }
                let eng = (line["engine"] as? [String: Any]) ?? line, sel = eng["modelSelection"] as? [String: Any]
                if let p = (eng["providerInstanceId"] as? String) ?? (sel?["instanceId"] as? String), !p.isEmpty { provID = p; eSeq = seq }
                if let m = sel?["model"] as? String, !m.isEmpty { modelID = m; eSeq = seq }
                if let o = sel?["options"] { opts = parseFallbackOptions(o) }
                if let c = eng["cwd"] as? String, !c.isEmpty, cwd == nil { cwd = c; wSeq = seq }
                if let r = eng["runtimeMode"] as? String, !r.isEmpty { rMode = r; mSeq = seq }
                if let i = (line["interactionMode"] as? String) ?? (eng["interactionMode"] as? String), !i.isEmpty { iMode = i; mSeq = seq }
            } else if type == "provider.switched" {
                let sel = line["modelSelection"] as? [String: Any]
                if let p = (line["providerInstanceId"] as? String) ?? (sel?["instanceId"] as? String), !p.isEmpty { provID = p; eSeq = seq }
                if let m = sel?["model"] as? String, !m.isEmpty { modelID = m; eSeq = seq }
            } else if type == "run.accepted", provID == nil, let exec = line["actualExecution"] as? [String: Any] {
                let sel = exec["modelSelection"] as? [String: Any]
                provID = (exec["providerInstanceId"] as? String) ?? (sel?["instanceId"] as? String)
                if modelID == nil { modelID = sel?["model"] as? String }
            }
        }
        return MobileWireHydratedThreadMetadata(
            machineNodeID: nodeID, machineDisplayName: displayName, rawThreadID: rawTID, title: title, projectID: projectID, parentThreadID: parentID,
            workspaceCwd: cwd, workspaceRoot: wsRoot, worktreePath: wtPath, branch: branch, providerInstanceID: provID, modelID: modelID, modelOptions: opts,
            interactionMode: iMode, runtimeMode: rMode, titleSeq: tSeq, engineSeq: eSeq, modeSeq: mSeq, workspaceSeq: wSeq, highestLineSeq: hiSeq,
            hydratedFromReadPage: true, hasAuthoritativeCard: false
        )
    }
    private static func fallbackSanitizeOptions(requestedJSON: String?, descriptorsJSON: String?, isCrossProvider: Bool) -> ([[String: Any]], [String]) {
        guard let reqStr = requestedJSON, let reqArr = (try? JSONSerialization.jsonObject(with: Data(reqStr.utf8))) as? [[String: Any]] else { return ([], []) }
        guard let descStr = descriptorsJSON, let descArr = (try? JSONSerialization.jsonObject(with: Data(descStr.utf8))) as? [[String: Any]] else {
            return isCrossProvider ? ([], reqArr.compactMap { $0["id"] as? String }) : (reqArr, [])
        }
        let allowed = Set(descArr.compactMap { $0["id"] as? String })
        var kept: [[String: Any]] = [], stripped: [String] = []
        for entry in reqArr { guard let id = entry["id"] as? String else { continue }; if allowed.contains(id) { kept.append(entry) } else { stripped.append(id) } }
        return (kept, stripped)
    }
    #endif
}

/// Extracted metadata from `read_page` log lines (`thread.created`, `thread.changed`,
/// `provider.switched`, `run.accepted`) used to hydrate remote subthreads lacking a cached card.
struct LiveThreadLogMetadata: Sendable, Equatable {
    let title: String?; let projectID: String?; let workspaceRoot: String?; let sideChatOfThreadID: String?
    let parentThreadID: String?; let lineageParentThreadID: String?; let lineageRelationship: String?
    let providerID: String?; let isArchived: Bool?
}

extension LiveGoatCoreClient {
    static let remoteProviderHydrationTimeoutMs: UInt64 = 5_000

    func fetchThreadSummary(
        environmentID: String, rawThreadID: String, fallbackPinned: Bool?, fallbackArchived: Bool?,
        remoteMachineName: String? = nil, parsedPageLines: [[String: Any]]? = nil
    ) async throws -> ThreadSummary {
        let parsedRemote = Self.parseRemoteThreadPrefix(rawThreadID)
        let pureRawID = parsedRemote?.rawThreadID ?? rawThreadID
        let rawEnv = parsedRemote?.nodeID ?? environmentID
        let logicalEnv = frames.catalog.transportEnvironmentID(forLocalNodeID: rawEnv) ?? rawEnv
        let scoped = HostScopedThreadID.format(environmentID: logicalEnv, threadID: pureRawID)
        if let live = frames.liveThreads().first(where: { $0.id == scoped || ($0.machineID == logicalEnv && HostScopedThreadID.rawThreadID(from: $0.id) == pureRawID) }) {
            return live.copying(isPinned: fallbackPinned ?? live.isPinned, isArchived: fallbackArchived ?? live.isArchived)
        }
        let cards = (try? bridge.queryShellCards(environmentID: logicalEnv, limit: 200)) ?? []
        if let card = cards.first(where: { $0.threadID == pureRawID }) {
            let catalog = frames.catalog
            let base = LiveGoatCoreClientProjections.projectThreadSummary(
                from: card, machineNameLookup: machineDisplayName(for:), environmentID: { catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 }
            )
            return base.copying(isPinned: fallbackPinned ?? base.isPinned, isArchived: fallbackArchived ?? base.isArchived)
        }
        let explicitName = remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue
        let knownMachineName = explicitName ?? machineDisplayName(for: logicalEnv)
        let machineNamesMap = [logicalEnv: knownMachineName]
        let indexedMeta = MobileWireRoutingBridge.lookupCardMetadata(
            bridge: bridge, nodeID: logicalEnv, rawThreadID: pureRawID,
            transportEnvironmentID: environmentID, machineNames: machineNamesMap
        )
        if let lines = parsedPageLines, !lines.isEmpty, !pureRawID.isEmpty {
            let fullPageJSON = LiveGoatCoreClientProjections.encodeJSON([
                "type": "page", "threadId": pureRawID,
                "machine": ["nodeId": logicalEnv, "name": knownMachineName],
                "lines": lines,
            ])
            _ = try? MobileWireRoutingBridge.hydrateReadPage(
                readPageJSON: fullPageJSON, requestedNodeID: logicalEnv, requestedThreadID: pureRawID,
                bridge: bridge, transportEnvironmentID: environmentID, machineNames: machineNamesMap
            )
        }
        let logMeta = parsedPageLines.flatMap { Self.extractThreadLogMetadata(from: $0, threadID: pureRawID, nodeID: logicalEnv) }
        let resolvedMachineName = explicitName ?? indexedMeta?.machineDisplayName ?? knownMachineName
        let resolvedProjectID = indexedMeta?.projectID ?? logMeta?.projectID
        let projectTitle = resolvedProjectID.flatMap { pid in frames.catalog.liveProjects(environmentID: logicalEnv).first(where: { $0.id == pid })?.title }
        return ThreadSummary(
            id: scoped, title: indexedMeta?.title ?? logMeta?.title ?? "", projectName: projectTitle ?? "",
            machineName: resolvedMachineName, previewText: "", runState: .idle, unreadCount: 0,
            isPinned: fallbackPinned ?? false, isArchived: fallbackArchived ?? (logMeta?.isArchived ?? false),
            isOwnedAgent: true, machineID: logicalEnv, status: .ready, projectID: resolvedProjectID ?? "", projectTitle: projectTitle,
            projectWorkspaceRoot: indexedMeta?.workspaceCwd ?? indexedMeta?.workspaceRoot ?? logMeta?.workspaceRoot,
            providerID: indexedMeta?.providerInstanceID ?? logMeta?.providerID,
            lineageParentThreadID: logMeta?.lineageParentThreadID, lineageRelationship: logMeta?.lineageRelationship,
            sideChatOfThreadID: logMeta?.sideChatOfThreadID, parentThreadID: indexedMeta?.parentThreadID ?? logMeta?.parentThreadID
        )
    }

    static func threadSummary(_ s: ThreadSummary, withMachineID machineID: String) -> ThreadSummary {
        guard s.machineID != machineID else { return s }
        return ThreadSummary(
            id: s.id, title: s.title, projectName: s.projectName, machineName: s.machineName, previewText: s.previewText,
            runState: s.runState, unreadCount: s.unreadCount, isPinned: s.isPinned, isArchived: s.isArchived, isOwnedAgent: s.isOwnedAgent,
            machineID: machineID, status: s.status, projectID: s.projectID, projectTitle: s.projectTitle,
            projectWorkspaceRoot: s.projectWorkspaceRoot, updatedAt: s.updatedAt, lastPromptAt: s.lastPromptAt,
            providerID: s.providerID, botSession: s.botSession, botID: s.botID, botWorkKind: s.botWorkKind, launchedBy: s.launchedBy,
            launchedByVia: s.launchedByVia, launchedByEnvironmentID: s.launchedByEnvironmentID,
            lineageParentThreadID: s.lineageParentThreadID, lineageRelationship: s.lineageRelationship,
            sideChatOfThreadID: s.sideChatOfThreadID, parentThreadID: s.parentThreadID, launchOrigin: s.launchOrigin,
            organizedParent: s.organizedParent, childCounts: s.childCounts, externalJob: s.externalJob, cardSequence: s.cardSequence,
            titleSource: s.titleSource
        )
    }

    func ensureRemoteProvidersHydrated(transportEnvironmentID: String, remoteNodeID: String, remoteMachineName: String? = nil) async {
        let transportEnv = transportEnvironmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let nodeID = remoteNodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !transportEnv.isEmpty, !nodeID.isEmpty, nodeID != transportEnv,
              frames.catalog.transportEnvironmentID(forLocalNodeID: nodeID) != transportEnv,
              (frames.catalog.liveModelsByEnvironment()[nodeID]?.models.isEmpty ?? true) else { return }
        let flightKey = "\(transportEnv)::\(nodeID)"
        let resolvedName = [remoteMachineName, frames.catalog.fleetPeer(nodeID: nodeID)?.label]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty } ?? nodeID
        let task: Task<Void, Never>? = lock.withLock {
            guard socketIDByEnv[transportEnv] != nil, !revokedEnvIDs.contains(transportEnv) else { return nil }
            if let inFlight = inFlightRemoteProviderHydrationTasks[flightKey] { return inFlight.task }
            let token = UUID()
            let created = Task<Void, Never> { [weak self] in
                guard let self else { return }
                defer { self.lock.withLock { if self.inFlightRemoteProviderHydrationTasks[flightKey]?.token == token { _ = self.inFlightRemoteProviderHydrationTasks.removeValue(forKey: flightKey) } } }
                let remoteWire: [String: Any] = ["nodeId": nodeID, "name": resolvedName]
                do {
                    let raw = try await self.performCanonicalRPC(
                        environmentID: transportEnv, method: "get_machine_new_thread_options",
                        paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["machine": remoteWire]),
                        clientRequestID: UUID().uuidString, timeoutMs: Self.remoteProviderHydrationTimeoutMs
                    )
                    guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else { return }
                    let val = (root["value"] as? [String: Any]) ?? root
                    let opts = (val["machineNewThreadOptions"] as? [String: Any]) ?? (root["machineNewThreadOptions"] as? [String: Any]) ?? val
                    guard let providers = opts["providers"] as? [[String: Any]], !providers.isEmpty else { return }
                    let frame: [String: Any] = ["providers": providers, "machine": remoteWire]
                    let catUpd = self.frames.catalog.updateProviders(from: frame, environmentID: transportEnv)
                    let drvUpd = self.frames.threadList.updateProviders(from: frame, environmentID: transportEnv)
                    if catUpd { self.handleRemoteProvidersUpdated(environmentID: nodeID) }
                    if catUpd || drvUpd { self.notifyWorkspaceChanged() }
                } catch { GoatCoreLog.warning("Remote provider hydration failed env=\(transportEnv) peer=\(nodeID): \(error)") }
            }
            inFlightRemoteProviderHydrationTasks[flightKey] = (token, created)
            return created
        }
        await task?.value
    }

    func cancelRemoteProviderHydrations(forTransport environmentID: String) {
        let prefix = "\(environmentID)::"
        let toCancel: [Task<Void, Never>] = lock.withLock {
            inFlightRemoteProviderHydrationTasks.keys.filter { $0.hasPrefix(prefix) }.compactMap { inFlightRemoteProviderHydrationTasks.removeValue(forKey: $0)?.task }
        }
        toCancel.forEach { $0.cancel() }
    }

    func handleRemoteProvidersUpdated(environmentID targetEnvironmentID: String) {
        let focused: (envID: String, rawThreadID: String)? = surfaceLock.withLock {
            guard case .thread(let envID, let rawThreadID) = focusedThreadSurface, !rawThreadID.isEmpty else { return nil }
            return (envID, rawThreadID)
        }
        guard let focused else { return }
        if focused.envID == targetEnvironmentID { notifyThreadChanged(environmentID: targetEnvironmentID, rawThreadID: focused.rawThreadID) }
        else if let remote = Self.parseRemoteThreadPrefix(focused.rawThreadID), remote.nodeID == targetEnvironmentID {
            notifyThreadChanged(environmentID: targetEnvironmentID, rawThreadID: remote.rawThreadID)
        }
    }

    /// Pure stateless parser extracting canonical thread metadata from `read_page` log lines via
    /// R-19B `remoteCatalogHydrateReadPage` (zero `CardIndexes` mutation side effects).
    static func extractThreadLogMetadata(
        from lines: [[String: Any]], threadID: String = "thread", nodeID: String? = nil
    ) -> LiveThreadLogMetadata? {
        guard !lines.isEmpty else { return nil }
        let pageJSON = LiveGoatCoreClientProjections.encodeJSON(["type": "page", "threadId": threadID, "lines": lines])
        let hydrated = try? MobileWireRoutingBridge.hydrateReadPage(readPageJSON: pageJSON, requestedNodeID: nodeID, requestedThreadID: threadID, bridge: nil)
        var title = hydrated?.title, sideChatOf: String?, parentID = hydrated?.parentThreadID
        var lineageParent = hydrated?.parentThreadID, lineageRel: String?, isArchived: Bool?, firstPrompt: String?
        let clean: (Any?) -> String? = { ($0 as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyFrameValue }
        for line in lines {
            switch clean(line["type"]) {
            case "thread.created":
                if let side = clean(line["sideChatOf"]) { sideChatOf = side }
                if let pObj = line["parent"] as? [String: Any], let pID = clean(pObj["threadId"]) {
                    parentID = pID; lineageParent = pID; lineageRel = clean(pObj["relationship"]) ?? clean(pObj["kind"]) ?? "subagent"
                } else if let fID = clean((line["forkedFrom"] as? [String: Any])?["threadId"]) { lineageParent = fID; lineageRel = "fork" }
                else if let lObj = line["launchedBy"] as? [String: Any], let lID = clean(lObj["threadId"]) { lineageParent = lID; lineageRel = clean(lObj["kind"]) }
            case "thread.changed":
                if line.keys.contains("archivedAt") { isArchived = clean(line["archivedAt"]) != nil }
            case "item.completed":
                if firstPrompt == nil, let item = line["item"] as? [String: Any], clean(item["type"]) == "user_message" { firstPrompt = clean(item["text"]) }
            default: break
            }
        }
        if title == nil, let prompt = firstPrompt {
            let derived = LiveThreadTitleSeed.threadTitleTextFromPrompt(prompt)
            if !derived.isEmpty { title = LiveThreadTitleSeed.truncate(derived) }
        }
        let projectID = hydrated?.projectID, workspaceRoot = hydrated?.worktreePath ?? hydrated?.workspaceCwd ?? hydrated?.workspaceRoot, providerID = hydrated?.providerInstanceID
        guard title != nil || projectID != nil || workspaceRoot != nil || sideChatOf != nil || parentID != nil || lineageParent != nil || providerID != nil || isArchived != nil else { return nil }
        return LiveThreadLogMetadata(
            title: title, projectID: projectID, workspaceRoot: workspaceRoot, sideChatOfThreadID: sideChatOf,
            parentThreadID: parentID, lineageParentThreadID: lineageParent, lineageRelationship: lineageRel,
            providerID: providerID, isArchived: isArchived
        )
    }
}
