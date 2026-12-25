import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - RS-9 & R-19A Mobile Wire Routing & Remote Command Gates Bridge

enum MobileWireRoutingError: Error, Equatable, Sendable {
    case invalidHostEnvironmentID, conflatedPenNodeID, invalidPenNodeID, invalidMachineName
    case invalidPoolOwner(reason: String), poolOwnerNotReady(phase: String)
    case invalidRoutePath, noReachableTransport, routeNotProxyable
    case invalidJSON(reason: String), missingField(field: String)
}

enum MobileWireRoutedRpcError: Error, Equatable, Sendable {
    case invalidIdentifier(field: String, reason: String)
    case invalidHostEnvironmentID(field: String)
    case conflatedPenNodeID(field: String)
    case invalidParamsJSON(reason: String)
    case reservedEnvelopeKey(key: String)
    case unparsedRemoteThreadID
    case invalidMachineRef(reason: String)
    case conflictingMachineTarget
    case localOnlyRemoteAttempt(method: String)
    case remoteUnsupported(method: String)
    case unknownRemoteMethod(method: String)
    case missingClientRequestID(method: String)
    case remoteCapabilityBlocked(method: String, category: String, code: String, reason: String, detail: String)
    case payloadTooLarge(bytes: UInt64, limit: UInt64)
}

struct MobileWirePairedHost: Equatable, Sendable {
    let environmentID: String; let penNodeID: String?; let displayName: String?
}

struct MobileWirePoolOwnerView: Equatable, Sendable {
    let v: UInt32; let clusterID: String; let nodeID: String
    let generation: UInt64; let rosterRevision: UInt64
    let phase: String; let hubManaged: Bool; let rosterBotIDs: [String]
}

struct MobileWireExpectedPoolOwner: Equatable, Sendable {
    let clusterID: String; let nodeID: String; let generation: UInt64
    let rosterRevision: UInt64; let wireJSON: String
}

struct MobileWirePenHttpTarget: Equatable, Sendable {
    let transportEnvID: String; let resolvedPath: String
    let machineQueryNodeID: String?; let isRelayed: Bool
}

struct MobileWireRemoteCommandGateFlags: Equatable, Sendable {
    var remotePanels: Bool = false; var remoteSettings: Bool = false
    var remoteStorageSupported: Bool? = nil; var remoteProviderSetup: Bool = false
    var remoteProviderFlowsSupported: Bool? = nil; var remoteMcpEdit: Bool = false
    var remoteSourceControl: Bool = false; var remoteComputerUse: Bool = false
    var remoteDevices: Bool = false; var remoteSecrets: Bool = false
    var remoteMemory: Bool = false; var remoteFleetRouting: Bool = false
    var remoteBots: Bool = false; var remoteSkillsMcp: Bool = false
    var remoteConversationBranching: Bool = false
}

struct MobileWireRemoteCommandBlock: Equatable, Sendable {
    let category: String; let code: String; let reason: String
    let detailMessage: String; let retryable: Bool
}

struct MobileWireRoutedRpcEnvelope: Equatable, Sendable {
    let method: String; let targetNodeID: String; let transportEnvID: String
    let isRemote: Bool; let injectedMachine: RemoteMachineWireTarget?
    let wireHeaderKind: String; let payloadJSON: String; let paramsJSON: String
}

/// Thin Swift facade over canonical Rust UniFFI exports (`mobile_wire_ffi`, `rpc_ffi`,
/// `remote_catalog_ffi`, `thread_control_ffi`, `usage_omitted_ffi`).
enum MobileWireRoutingBridge {
    private static let reservedEnvelopeKeys: Set<String> = ["type", "reqId", "clientRequestId", "subId"]
    private static let threadScopedRemoteMethods: Set<String> = ["forge_providers", "rescan_global_skills", "remove_worktree", "workspace_write_file", "set_thread_project"]
    private static let remoteUpdateBotAllowedKeys: Set<String> = ["botId", "machine", "expectedPoolOwner", "defaultModelSelection"]

    /// Strict JSON boolean extraction (rejects numeric `0`/`1` `NSNumber`, matching Rust `Value::as_bool`).
    static func exactJSONBool(_ raw: Any?) -> Bool? {
        guard let num = raw as? NSNumber, CFGetTypeID(num) == CFBooleanGetTypeID() else { return nil }
        return num.boolValue
    }

    // MARK: - RS-9 ID-Space & Routing

    static func isValidPenNodeID(_ raw: String) -> Bool {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireIsValidPenNodeId(raw: raw)
        #else
        let bytes = raw.utf8
        return bytes.count == 26 && bytes.allSatisfy { ($0 >= 0x61 && $0 <= 0x7A) || ($0 >= 0x32 && $0 <= 0x37) }
        #endif
    }

    static func isValidHostEnvironmentID(_ raw: String) -> Bool {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireIsValidHostEnvironmentId(raw: raw)
        #else
        let bytes = Array(raw.utf8)
        guard !bytes.isEmpty, bytes.count <= 256, !isValidPenNodeID(raw) else { return false }
        return bytes.enumerated().allSatisfy { idx, b in
            let alnum = (b >= 0x30 && b <= 0x39) || (b >= 0x41 && b <= 0x5A) || (b >= 0x61 && b <= 0x7A)
            return alnum || (idx > 0 && (b == 0x2E || b == 0x5F || b == 0x2D))
        }
        #endif
    }

    private static func isUnparsedRemoteID(_ id: String) -> Bool {
        parseRemoteThreadID(id) != nil || id.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("goat2-remote:")
    }

    static func parseRemoteThreadID(_ threadID: String) -> (nodeID: String, rawThreadID: String)? {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireParseRemoteThreadId(threadId: threadID).map { ($0.machineNodeId, $0.rawThreadId) }
        #else
        let prefix = "goat2-remote:"
        guard threadID.hasPrefix(prefix) else { return nil }
        let rest = threadID.dropFirst(prefix.count)
        guard let colon = rest.firstIndex(of: ":") else { return nil }
        let encodedNode = String(rest[..<colon])
        let raw = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        let node = (encodedNode.removingPercentEncoding ?? encodedNode).trimmingCharacters(in: .whitespacesAndNewlines)
        return (!node.isEmpty && !raw.isEmpty) ? (node, raw) : nil
        #endif
    }

    static func encodeRemoteThreadID(machineNodeID: String, rawThreadID: String) throws -> String {
        #if canImport(GoatClientCore)
        do { return try GoatClientCore.wireEncodeRemoteThreadId(machineNodeId: machineNodeID, rawThreadId: rawThreadID) }
        catch let err as FfiMobileWireError { throw mapWireError(err) }
        #else
        let node = machineNodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        let raw = rawThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(node) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(node), !raw.isEmpty else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        let enc = node.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(CharacterSet(charactersIn: "-_.~"))) ?? node
        return "goat2-remote:\(enc):\(raw)"
        #endif
    }

    static func resolveWireMachineRef(targetEnvID: String, pairedHosts: [MobileWirePairedHost]) throws -> RemoteMachineWireTarget {
        #if canImport(GoatClientCore)
        do {
            let ffiHosts = pairedHosts.map { FfiWirePairedHost(environmentId: $0.environmentID, penNodeId: $0.penNodeID, displayName: $0.displayName) }
            let ref = try GoatClientCore.wireResolveMachineRef(targetEnvId: targetEnvID, pairedHosts: ffiHosts)
            return RemoteMachineWireTarget(nodeID: ref.nodeId, name: ref.name)
        } catch let err as FfiMobileWireError { throw mapWireError(err) }
        #else
        let target = targetEnvID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(target) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(target) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        let display = pairedHosts.first(where: { $0.environmentID.trimmingCharacters(in: .whitespacesAndNewlines) == target })?
            .displayName?.trimmingCharacters(in: .whitespacesAndNewlines)
        return RemoteMachineWireTarget(nodeID: target, name: (display?.isEmpty == false) ? display! : target)
        #endif
    }

    static func resolveExpectedPoolOwner(
        targetEnvID: String, threadKind: String, botID: String? = nil, poolOwner: MobileWirePoolOwnerView?
    ) throws -> MobileWireExpectedPoolOwner? {
        #if canImport(GoatClientCore)
        do {
            let ffiOwner = poolOwner.map {
                FfiWirePoolOwnerView(v: $0.v, clusterId: $0.clusterID, nodeId: $0.nodeID, generation: $0.generation,
                                     rosterRevision: $0.rosterRevision, phase: $0.phase, hubManaged: $0.hubManaged, rosterBotIds: $0.rosterBotIDs)
            }
            guard let r = try GoatClientCore.wireResolveExpectedPoolOwner(targetEnvId: targetEnvID, threadKind: threadKind, botId: botID, poolOwner: ffiOwner) else { return nil }
            return MobileWireExpectedPoolOwner(clusterID: r.clusterId, nodeID: r.nodeId, generation: r.generation, rosterRevision: r.rosterRevision, wireJSON: r.wireJson)
        } catch let err as FfiMobileWireError { throw mapWireError(err) }
        #else
        let target = targetEnvID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(target) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(target) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        guard threadKind.trimmingCharacters(in: .whitespacesAndNewlines) == "bot", let owner = poolOwner, owner.hubManaged else { return nil }
        let ownerNode = owner.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(ownerNode) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(ownerNode) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        let clusterID = owner.clusterID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isValidHostEnvironmentID(clusterID) else { throw MobileWireRoutingError.invalidPoolOwner(reason: "invalid clusterId") }
        guard owner.v == 1 else { throw MobileWireRoutingError.invalidPoolOwner(reason: "unsupported pool owner version \(owner.v)") }
        guard owner.generation > 0, owner.rosterRevision > 0 else { throw MobileWireRoutingError.invalidPoolOwner(reason: "generation and rosterRevision must be >= 1") }
        guard ownerNode == target else { return nil }
        let phase = owner.phase.trimmingCharacters(in: .whitespacesAndNewlines)
        guard phase == "ready" else { throw MobileWireRoutingError.poolOwnerNotReady(phase: phase) }
        if let bid = botID?.trimmingCharacters(in: .whitespacesAndNewlines), !bid.isEmpty, !owner.rosterBotIDs.isEmpty, !owner.rosterBotIDs.contains(bid) { return nil }
        let wireJSON = LiveGoatCoreClientProjections.encodeJSON(["clusterId": clusterID, "nodeId": ownerNode, "generation": String(owner.generation), "rosterRevision": String(owner.rosterRevision)])
        return MobileWireExpectedPoolOwner(clusterID: clusterID, nodeID: ownerNode, generation: owner.generation, rosterRevision: owner.rosterRevision, wireJSON: wireJSON)
        #endif
    }

    static func resolvePenHttpTarget(targetEnvID: String, routePath: String, pairedHosts: [MobileWirePairedHost], fleetHub: String?) throws -> MobileWirePenHttpTarget {
        #if canImport(GoatClientCore)
        do {
            let ffiHosts = pairedHosts.map { FfiWirePairedHost(environmentId: $0.environmentID, penNodeId: $0.penNodeID, displayName: $0.displayName) }
            let t = try GoatClientCore.wireResolvePenHttpTarget(targetEnvId: targetEnvID, routePath: routePath, pairedHosts: ffiHosts, fleetHub: fleetHub)
            return MobileWirePenHttpTarget(transportEnvID: t.transportEnvId, resolvedPath: t.resolvedPath, machineQueryNodeID: t.machineQueryNodeId, isRelayed: t.isRelayed)
        } catch let err as FfiMobileWireError { throw mapWireError(err) }
        #else
        let target = targetEnvID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(target) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(target) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        guard routePath.hasPrefix("/"), !routePath.contains("://"), !routePath.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else {
            throw MobileWireRoutingError.invalidRoutePath
        }
        if pairedHosts.contains(where: { $0.environmentID.trimmingCharacters(in: .whitespacesAndNewlines) == target }) {
            return MobileWirePenHttpTarget(transportEnvID: target, resolvedPath: routePath, machineQueryNodeID: nil, isRelayed: false)
        }
        guard let rawHub = fleetHub?.trimmingCharacters(in: .whitespacesAndNewlines), !rawHub.isEmpty else { throw MobileWireRoutingError.noReachableTransport }
        if isValidPenNodeID(rawHub) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(rawHub) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        if rawHub == target { return MobileWirePenHttpTarget(transportEnvID: rawHub, resolvedPath: routePath, machineQueryNodeID: nil, isRelayed: false) }
        let segs = String(routePath.split(separator: "?", maxSplits: 1).first ?? Substring(routePath)).split(separator: "/").map(String.init)
        let proxyable = (segs.count == 4 && segs[0] == "api" && segs[1] == "bots" && segs[2] == "avatars")
            || (segs.count == 3 && segs[0] == "api" && segs[1] == "media-gen" && (segs[2] == "generate-image" || segs[2] == "library"))
            || (segs.count == 4 && segs[0] == "api" && segs[1] == "media-gen" && segs[2] == "file")
            || (segs.count >= 3 && segs[0] == "api" && segs[1] == "bots" && segs[2] == "connectors")
        guard proxyable else { throw MobileWireRoutingError.routeNotProxyable }
        let enc = target.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(CharacterSet(charactersIn: "-_.~"))) ?? target
        let parts = routePath.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
        let beforeFrag = String(parts[0]), frag = parts.count > 1 ? "#\(parts[1])" : ""
        let resolved: String
        if let qIdx = beforeFrag.firstIndex(of: "?") {
            let kept = beforeFrag[beforeFrag.index(after: qIdx)...].split(separator: "&").filter { !$0.isEmpty && $0.split(separator: "=", maxSplits: 1).first != "machine" }.map(String.init)
            resolved = "\(beforeFrag[..<qIdx])?\((kept + ["machine=\(enc)"]).joined(separator: "&"))"
        } else { resolved = "\(beforeFrag)?machine=\(enc)" }
        return MobileWirePenHttpTarget(transportEnvID: rawHub, resolvedPath: resolved + frag, machineQueryNodeID: target, isRelayed: true)
        #endif
    }

    static func resolvePenRelays(relays: [String], directEndpoints: [String], defaultRelays: [String]) -> [String] {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireResolvePenRelays(relays: relays, directEndpoints: directEndpoints, defaultRelays: defaultRelays)
        #else
        let clean: ([String]) -> [String] = { $0.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty } }
        let explicit = clean(relays)
        if !explicit.isEmpty { return explicit }
        return directEndpoints.contains(where: { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) ? [] : clean(defaultRelays)
        #endif
    }

    // MARK: - R-19A Routed RPC Envelopes & Remote Command Gates

    static func defaultRemoteCommandGateFlags() -> MobileWireRemoteCommandGateFlags {
        #if canImport(GoatClientCore)
        return fromFfiGateFlags(GoatClientCore.defaultRemoteCommandGateFlags())
        #else
        return MobileWireRemoteCommandGateFlags()
        #endif
    }

    static func allSupportedRemoteCommandGateFlags() -> MobileWireRemoteCommandGateFlags {
        #if canImport(GoatClientCore)
        return fromFfiGateFlags(GoatClientCore.allSupportedRemoteCommandGateFlags())
        #else
        return MobileWireRemoteCommandGateFlags(
            remotePanels: true, remoteSettings: true, remoteStorageSupported: true, remoteProviderSetup: true,
            remoteProviderFlowsSupported: true, remoteMcpEdit: true, remoteSourceControl: true, remoteComputerUse: true,
            remoteDevices: true, remoteSecrets: true, remoteMemory: true, remoteFleetRouting: true, remoteBots: true, remoteSkillsMcp: true,
            remoteConversationBranching: true
        )
        #endif
    }

    static func parseRemoteGateFlags(fromHostStatusJSON hostStatusJSON: String) throws -> MobileWireRemoteCommandGateFlags {
        #if canImport(GoatClientCore)
        do { return fromFfiGateFlags(try GoatClientCore.wireParseRemoteGateFlagsJson(hostStatusJson: hostStatusJSON)) }
        catch let err as FfiMobileWireError { throw mapWireError(err) }
        #else
        guard let obj = LiveGoatCoreClientProjections.parseJSONObject(hostStatusJSON) else {
            throw MobileWireRoutingError.invalidJSON(reason: "host_status JSON must be an object")
        }
        guard (obj["type"] as? String) == "host_status" else {
            throw MobileWireRoutingError.invalidJSON(reason: "expected host_status frame type")
        }
        let b: (String) -> Bool = { exactJSONBool(obj[$0]) == true }
        return MobileWireRemoteCommandGateFlags(
            remotePanels: b("remotePanels"), remoteSettings: b("remoteSettings"),
            remoteStorageSupported: b("remoteStorage"), remoteProviderSetup: b("remoteProviderSetup"),
            remoteProviderFlowsSupported: b("remoteProviderFlows"), remoteMcpEdit: b("remoteMcpEdit"),
            remoteSourceControl: b("remoteSourceControl"), remoteComputerUse: b("remoteComputerUse"),
            remoteDevices: b("remoteDevices"), remoteSecrets: b("remoteSecrets"),
            remoteMemory: b("remoteMemory"), remoteFleetRouting: b("remoteFleetRouting"),
            remoteBots: b("remoteBots"), remoteSkillsMcp: b("remoteSkillsMcp"),
            remoteConversationBranching: b("remoteConversationBranching")
        )
        #endif
    }

    /// Whether this build can name another machine in the frame at all, for a host that opens every gate. Screens ask this
    /// next to the host's own flag. Sending asks the overload below with the flags of the host that would carry the frame.
    static func methodSupportsRemoteMachine(_ method: String) -> Bool {
        methodSupportsRemoteMachine(method, gateFlags: allSupportedRemoteCommandGateFlags())
    }

    static func methodSupportsRemoteMachine(_ method: String, gateFlags: MobileWireRemoteCommandGateFlags?) -> Bool {
        if MobileWireRemoteBranching.gatedMethods.contains(method) {
            return MobileWireRemoteBranching.isOpen(method, gateFlags: gateFlags)
        }
        #if canImport(GoatClientCore)
        return GoatClientCore.wireMethodSupportsRemoteMachine(method: method)
        #else
        return fallbackOptionalMachineMethods.contains(method) || fallbackRequiredMachineMethods.contains(method)
        #endif
    }

    static func classifyClientFrameMachineSupport(_ method: String) -> String? {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireClassifyClientFrameMachineSupport(method: method)
        #else
        if fallbackOptionalMachineMethods.contains(method) { return "optional_machine_ref" }
        if fallbackRequiredMachineMethods.contains(method) { return "required_machine_ref" }
        if MobileWireRemoteBranching.gatedMethods.contains(method) { return "machine_scoped_but_refused" }
        if method == "desktop_screen_attach" { return "screen_relay_machine" }
        if fallbackLocalOnlyMethods.contains(method) { return "local_only" }
        return nil
        #endif
    }

    /// Evaluates R-19A remote machine support + paired phone 1-hop policy (`phone_policy.rs`),
    /// probing with a clean sanitized payload so caller fields (`cwd`, reserved keys, Pen IDs)
    /// can never short-circuit `LocalUiOnly` checks and fail open.
    /// The branch frames also need the flags of the host that would forward them. Without flags they stay closed.
    static func isPhoneAllowedRemoteMachineMethod(
        _ method: String, paramsJSON: String, gateFlags: MobileWireRemoteCommandGateFlags? = nil
    ) -> Bool {
        guard methodSupportsRemoteMachine(method, gateFlags: gateFlags) else { return false }
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON)
        let isBranching = MobileWireRemoteBranching.gatedMethods.contains(method)
        if isBranching, !MobileWireRemoteBranching.allowsPhoneParams(method, params: parsed) { return false }
        let hasThreadID = ((parsed?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
        if threadScopedRemoteMethods.contains(method) { return hasThreadID }
        if method == "update_bot" {
            guard let obj = parsed,
                  obj["expectedPoolOwner"] != nil, !(obj["expectedPoolOwner"] is NSNull),
                  obj["defaultModelSelection"] != nil, !(obj["defaultModelSelection"] is NSNull),
                  obj.keys.allSatisfy({ remoteUpdateBotAllowedKeys.contains($0) }) else { return false }
        }
        #if canImport(GoatClientCore)
        var probe: [String: Any] = ["machine": ["nodeId": "probe-remote-host", "name": "Probe"]]
        if hasThreadID { probe["threadId"] = "probe-thread" }
        if method == "checkpoint_restore" { probe["dryRun"] = true }
        if method == "update_bot" {
            probe["expectedPoolOwner"] = ["clusterId": "probe-cluster", "nodeId": "probe-remote-host", "generation": "1", "rosterRevision": "1"]
            probe["defaultModelSelection"] = ["instanceId": "probe-provider", "model": "probe-model"]
        }
        let check = GoatClientCore.wireValidatePhoneClientFrame(method: method, paramsJson: LiveGoatCoreClientProjections.encodeJSON(probe))
        return check.valid || check.errorCode == "contract_schema_rejected"
        #else
        return isBranching || method == "update_bot" || fallbackPhoneAllowedRemoteMethods.contains(method)
        #endif
    }

    static func checkRemoteCommandGate(
        method: String, paramsJSON: String, machine: RemoteMachineWireTarget?, gateFlags: MobileWireRemoteCommandGateFlags
    ) throws -> MobileWireRemoteCommandBlock? {
        #if canImport(GoatClientCore)
        do {
            let ffiMachine = machine.map { FfiWireMachineRef(nodeId: $0.nodeID, name: $0.name) }
            guard let block = try GoatClientCore.wireCheckRemoteCommandGate(
                method: method, paramsJson: paramsJSON, machine: ffiMachine, gateFlags: toFfiGateFlags(gateFlags)
            ) else { return nil }
            return MobileWireRemoteCommandBlock(category: block.category, code: block.code, reason: block.reason,
                                                detailMessage: block.detailMessage, retryable: block.retryable)
        } catch let err as FfiMobileWireError { throw mapWireError(err) }
        #else
        guard let obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) else {
            throw MobileWireRoutingError.invalidJSON(reason: "params_json must be a JSON object")
        }
        if let tid = obj["threadId"], !(tid is NSNull), !(tid is String) {
            throw MobileWireRoutingError.invalidJSON(reason: "params_json.threadId must be a string")
        }
        guard let machine else { return nil }
        let node = machine.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(node) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(node) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        let trimmedName = machine.name.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedName.utf16.count > 256 || trimmedName.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) || $0.value == 0x2028 || $0.value == 0x2029 }) {
            throw MobileWireRoutingError.invalidMachineName
        }
        let label = trimmedName.isEmpty ? node : trimmedName
        let hasTID = (obj["threadId"] as? String)?.isEmpty == false
        if MobileWireRemoteBranching.gatedMethods.contains(method), !gateFlags.remoteConversationBranching {
            return MobileWireRemoteBranching.outdatedHostBlock(machineLabel: label)
        }
        if !gateFlags.remotePanels && (fallbackRemotePanelCommands.contains(method) || (method == "list_refs" && hasTID)) && !(method == "forge_providers" && !hasTID) {
            return .init(category: "panels", code: "unavailable", reason: "remote_outdated",
                         detailMessage: "This host runs an older GOAT 2; update it to use remote Files, terminal and Git on \(label).", retryable: false)
        }
        func settingsBlock(_ supported: Bool) -> MobileWireRemoteCommandBlock? {
            supported ? nil : .init(category: "settings", code: "failed_precondition", reason: "remote_outdated",
                                    detailMessage: "This host runs an older GOAT 2; update it to manage settings on \(label).", retryable: false)
        }
        if method == "run_storage_cleanup" || method == "subscribe_storage_cleanup" {
            return gateFlags.remoteStorageSupported == true ? nil : .init(category: "storage", code: "failed_precondition", reason: "remote_outdated",
                                                                          detailMessage: "This host runs an older GOAT 2; update it to manage storage on \(label).", retryable: false)
        }
        if fallbackRemoteProviderSetupCommands.contains(method) { return settingsBlock(gateFlags.remoteProviderSetup) }
        if method == "upsert_mcp_server" { return settingsBlock(gateFlags.remoteMcpEdit) }
        if method == "forge_github_app" || (method == "forge_providers" && !hasTID) { return settingsBlock(gateFlags.remoteSourceControl) }
        if ["computer_use_permissions", "computer_use_install_driver", "list_computer_use_apps", "revoke_computer_use_app"].contains(method) { return settingsBlock(gateFlags.remoteComputerUse) }
        if method == "device_settings" { return settingsBlock(gateFlags.remoteDevices) }
        if ["list_secrets", "create_secret", "rotate_secret", "revoke_secret"].contains(method) { return settingsBlock(gateFlags.remoteSecrets) }
        if method.hasPrefix("memory_"), method != "memory_turn_receipt" { return settingsBlock(gateFlags.remoteMemory) }
        if method == "fleet_routing" { return settingsBlock(gateFlags.remoteFleetRouting) }
        if fallbackRemoteBotCommands.contains(method) { return settingsBlock(gateFlags.remoteBots) }
        if fallbackRemoteSkillsMcpCommands.contains(method), !hasTID { return settingsBlock(gateFlags.remoteSkillsMcp) }
        if fallbackRemoteProviderFlowCommands.contains(method), gateFlags.remoteProviderFlowsSupported != true {
            return .init(category: "provider_flows", code: "failed_precondition", reason: "remote_outdated",
                         detailMessage: "Update GOAT 2 on this machine to install or sign in to providers on \(label) from here.", retryable: false)
        }
        return (!gateFlags.remoteSettings && fallbackRemoteSettingsCommands.contains(method)) ? settingsBlock(false) : nil
        #endif
    }

    static func buildRoutedRpcEnvelope(
        method: String, paramsJSON: String, targetNodeID: String, targetMachineName: String? = nil,
        transportEnvID: String, reqID: String, clientRequestID: String?, gateFlags: MobileWireRemoteCommandGateFlags? = nil
    ) throws -> MobileWireRoutedRpcEnvelope {
        let normalizedParams = paramsJSON.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "{}" : paramsJSON
        // The core also routes frames a phone may not send (undoing a restore, restoring without a preview).
        if MobileWireRemoteBranching.gatedMethods.contains(method),
           targetNodeID.trimmingCharacters(in: .whitespacesAndNewlines) != transportEnvID.trimmingCharacters(in: .whitespacesAndNewlines),
           !isPhoneAllowedRemoteMachineMethod(method, paramsJSON: normalizedParams, gateFlags: gateFlags) {
            throw MobileWireRoutedRpcError.remoteUnsupported(method: method)
        }
        #if canImport(GoatClientCore)
        do {
            let env = try GoatClientCore.wireBuildRoutedRpcEnvelopeWithGates(
                method: method, paramsJson: normalizedParams, targetNodeId: targetNodeID,
                targetMachineName: targetMachineName, transportEnvId: transportEnvID,
                reqId: reqID, clientRequestId: clientRequestID, gateFlags: gateFlags.map(toFfiGateFlags)
            )
            let strippedParams = stripEnvelopeHeaders(from: env.payloadJson, fallback: normalizedParams)
            return MobileWireRoutedRpcEnvelope(
                method: env.method, targetNodeID: env.targetNodeId, transportEnvID: env.transportEnvId,
                isRemote: env.isRemote,
                injectedMachine: env.injectedMachine.map { RemoteMachineWireTarget(nodeID: $0.nodeId, name: $0.name) },
                wireHeaderKind: env.wireHeaderKind, payloadJSON: env.payloadJson, paramsJSON: strippedParams
            )
        } catch let err as FfiRoutedRpcError { throw mapRoutedRpcError(err) }
        #else
        let target = targetNodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        let transport = transportEnvID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(target) { throw MobileWireRoutedRpcError.conflatedPenNodeID(field: "target_node_id") }
        guard isValidHostEnvironmentID(target) else { throw MobileWireRoutedRpcError.invalidHostEnvironmentID(field: "target_node_id") }
        if isValidPenNodeID(transport) { throw MobileWireRoutedRpcError.conflatedPenNodeID(field: "transport_env_id") }
        guard isValidHostEnvironmentID(transport) else { throw MobileWireRoutedRpcError.invalidHostEnvironmentID(field: "transport_env_id") }
        guard var obj = LiveGoatCoreClientProjections.parseJSONObject(normalizedParams) else {
            throw MobileWireRoutedRpcError.invalidParamsJSON(reason: "params_json must be a JSON object")
        }
        for key in reservedEnvelopeKeys where obj.keys.contains(key) { throw MobileWireRoutedRpcError.reservedEnvelopeKey(key: key) }
        for field in ["threadId", "targetThreadId", "parentThreadId", "sideChatOf"] {
            if let val = obj[field], !(val is NSNull) {
                guard let tid = val as? String else { throw MobileWireRoutedRpcError.invalidParamsJSON(reason: "params_json.\(field) must be a string") }
                if isUnparsedRemoteID(tid) { throw MobileWireRoutedRpcError.unparsedRemoteThreadID }
            }
        }
        // mark_read_many names its threads in entries.
        for entry in obj["entries"] as? [[String: Any]] ?? [] {
            if let tid = entry["threadId"] as? String, isUnparsedRemoteID(tid) { throw MobileWireRoutedRpcError.unparsedRemoteThreadID }
        }
        let isRemote = (target != transport), support = classifyClientFrameMachineSupport(method)
        let headerKind = fallbackWireHeaderKind(for: method)
        var existingMachine: RemoteMachineWireTarget?
        if let rawM = obj["machine"], !(support == "screen_relay_machine" && !isRemote) {
            guard let mObj = rawM as? [String: Any], mObj.keys.allSatisfy({ $0 == "nodeId" || $0 == "name" }),
                  let mNodeRaw = mObj["nodeId"] as? String, let mNameRaw = mObj["name"] as? String else {
                throw MobileWireRoutedRpcError.invalidMachineRef(reason: "machine must be a closed { nodeId, name } object")
            }
            let mNode = mNodeRaw.trimmingCharacters(in: .whitespacesAndNewlines), mName = mNameRaw.trimmingCharacters(in: .whitespacesAndNewlines)
            if isValidPenNodeID(mNode) { throw MobileWireRoutedRpcError.conflatedPenNodeID(field: "params.machine.nodeId") }
            guard isValidHostEnvironmentID(mNode) else { throw MobileWireRoutedRpcError.invalidHostEnvironmentID(field: "params.machine.nodeId") }
            guard !mName.isEmpty else { throw MobileWireRoutedRpcError.invalidMachineRef(reason: "machine.name must be non-empty") }
            if mNode != target { throw MobileWireRoutedRpcError.conflictingMachineTarget }
            existingMachine = RemoteMachineWireTarget(nodeID: mNode, name: mName)
        }
        let cleanedName = targetMachineName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedName = existingMachine?.name ?? ((cleanedName?.isEmpty == false) ? cleanedName! : target)
        let injected: RemoteMachineWireTarget?
        if isRemote {
            switch support {
            // The branch frames got here past the phone check above, so the host's flag is on.
            case "optional_machine_ref", "required_machine_ref", "machine_scoped_but_refused":
                let mRef = RemoteMachineWireTarget(nodeID: target, name: resolvedName)
                if let flags = gateFlags {
                    do {
                        if let block = try checkRemoteCommandGate(method: method, paramsJSON: normalizedParams, machine: mRef, gateFlags: flags) {
                            throw MobileWireRoutedRpcError.remoteCapabilityBlocked(method: method, category: block.category, code: block.code, reason: block.reason, detail: block.detailMessage)
                        }
                    } catch let routed as MobileWireRoutedRpcError { throw routed }
                    catch let wireErr as MobileWireRoutingError { throw mapFallbackGateError(wireErr) }
                }
                obj["machine"] = ["nodeId": mRef.nodeID, "name": mRef.name]; injected = mRef
            case "local_only", "screen_relay_machine": throw MobileWireRoutedRpcError.localOnlyRemoteAttempt(method: method)
            default: throw MobileWireRoutedRpcError.unknownRemoteMethod(method: method)
            }
        } else if support == "required_machine_ref" {
            let mRef = RemoteMachineWireTarget(nodeID: target, name: resolvedName)
            obj["machine"] = ["nodeId": mRef.nodeID, "name": mRef.name]; injected = mRef
        } else {
            if (support == "local_only" || support == nil) && existingMachine != nil { throw MobileWireRoutedRpcError.localOnlyRemoteAttempt(method: method) }
            if support == "optional_machine_ref" || support == "machine_scoped_but_refused" { obj.removeValue(forKey: "machine") }
            injected = nil
        }
        let paramsOut = LiveGoatCoreClientProjections.encodeJSON(obj)
        var envelopeObj = obj; envelopeObj["type"] = method
        switch headerKind {
        case "command":
            envelopeObj["reqId"] = reqID
            if let cid = clientRequestID { envelopeObj["clientRequestId"] = cid }
            else if support != nil { throw MobileWireRoutedRpcError.missingClientRequestID(method: method) }
        case "request_no_client_request_id": envelopeObj["reqId"] = reqID
        case "subscription": envelopeObj["subId"] = reqID
        default: break
        }
        return MobileWireRoutedRpcEnvelope(
            method: method, targetNodeID: target, transportEnvID: transport, isRemote: isRemote,
            injectedMachine: injected, wireHeaderKind: headerKind,
            payloadJSON: LiveGoatCoreClientProjections.encodeJSON(envelopeObj), paramsJSON: paramsOut
        )
        #endif
    }

    private static func stripEnvelopeHeaders(from payloadJSON: String, fallback: String) -> String {
        guard var obj = LiveGoatCoreClientProjections.parseJSONObject(payloadJSON) else { return fallback }
        for key in reservedEnvelopeKeys { obj.removeValue(forKey: key) }
        return LiveGoatCoreClientProjections.encodeJSON(obj)
    }

    #if canImport(GoatClientCore)
    private static func toFfiGateFlags(_ f: MobileWireRemoteCommandGateFlags) -> FfiRemoteCommandGateFlags {
        // Field by field: the generated initializer has one more argument from #7061 on.
        var ffi = FfiRemoteCommandGateFlags.closed(branching: f.remoteConversationBranching)
        ffi.remotePanels = f.remotePanels; ffi.remoteSettings = f.remoteSettings
        ffi.remoteStorageSupported = f.remoteStorageSupported; ffi.remoteProviderSetup = f.remoteProviderSetup
        ffi.remoteProviderFlowsSupported = f.remoteProviderFlowsSupported; ffi.remoteMcpEdit = f.remoteMcpEdit
        ffi.remoteSourceControl = f.remoteSourceControl; ffi.remoteComputerUse = f.remoteComputerUse
        ffi.remoteDevices = f.remoteDevices; ffi.remoteSecrets = f.remoteSecrets; ffi.remoteMemory = f.remoteMemory
        ffi.remoteFleetRouting = f.remoteFleetRouting; ffi.remoteBots = f.remoteBots; ffi.remoteSkillsMcp = f.remoteSkillsMcp
        return ffi
    }
    private static func fromFfiGateFlags(_ f: FfiRemoteCommandGateFlags) -> MobileWireRemoteCommandGateFlags {
        MobileWireRemoteCommandGateFlags(
            remotePanels: f.remotePanels, remoteSettings: f.remoteSettings, remoteStorageSupported: f.remoteStorageSupported,
            remoteProviderSetup: f.remoteProviderSetup, remoteProviderFlowsSupported: f.remoteProviderFlowsSupported,
            remoteMcpEdit: f.remoteMcpEdit, remoteSourceControl: f.remoteSourceControl, remoteComputerUse: f.remoteComputerUse,
            remoteDevices: f.remoteDevices, remoteSecrets: f.remoteSecrets, remoteMemory: f.remoteMemory,
            remoteFleetRouting: f.remoteFleetRouting, remoteBots: f.remoteBots, remoteSkillsMcp: f.remoteSkillsMcp,
            remoteConversationBranching: f.branchingFlag
        )
    }
    static func mapWireError(_ e: FfiMobileWireError) -> MobileWireRoutingError {
        switch e {
        case .InvalidHostEnvironmentId: .invalidHostEnvironmentID; case .ConflatedPenNodeId: .conflatedPenNodeID
        case .InvalidPenNodeId: .invalidPenNodeID; case .InvalidMachineName: .invalidMachineName
        case .InvalidPoolOwner(let r): .invalidPoolOwner(reason: r); case .PoolOwnerNotReady(let p): .poolOwnerNotReady(phase: p)
        case .InvalidRoutePath: .invalidRoutePath; case .NoReachableTransport: .noReachableTransport
        case .RouteNotProxyable: .routeNotProxyable; case .InvalidJson(let r): .invalidJSON(reason: r)
        case .MissingField(let f): .missingField(field: f)
        }
    }
    private static func mapRoutedRpcError(_ e: FfiRoutedRpcError) -> MobileWireRoutedRpcError {
        switch e {
        case .InvalidIdentifier(let f, let r): .invalidIdentifier(field: f, reason: r)
        case .InvalidHostEnvironmentId(let f): .invalidHostEnvironmentID(field: f)
        case .ConflatedPenNodeId(let f): .conflatedPenNodeID(field: f)
        case .InvalidParamsJson(let r): .invalidParamsJSON(reason: r)
        case .ReservedEnvelopeKey(let k): .reservedEnvelopeKey(key: k)
        case .UnparsedRemoteThreadId: .unparsedRemoteThreadID
        case .InvalidMachineRef(let r): .invalidMachineRef(reason: r)
        case .ConflictingMachineTarget: .conflictingMachineTarget
        case .LocalOnlyRemoteAttempt(let m): .localOnlyRemoteAttempt(method: m)
        case .RemoteUnsupported(let m): .remoteUnsupported(method: m)
        case .UnknownRemoteMethod(let m): .unknownRemoteMethod(method: m)
        case .MissingClientRequestId(let m): .missingClientRequestID(method: m)
        case .RemoteCapabilityBlocked(let m, let cat, let code, let reason, let detail):
            .remoteCapabilityBlocked(method: m, category: cat, code: code, reason: reason, detail: detail)
        case .PayloadTooLarge(let b, let l): .payloadTooLarge(bytes: b, limit: l)
        }
    }
    #else
    private static func mapFallbackGateError(_ err: MobileWireRoutingError) -> MobileWireRoutedRpcError {
        switch err {
        case .conflatedPenNodeID: .conflatedPenNodeID(field: "target_node_id")
        case .invalidHostEnvironmentID: .invalidHostEnvironmentID(field: "target_node_id")
        case .invalidMachineName: .invalidMachineRef(reason: "invalid machine name")
        case .invalidJSON(let r): .invalidParamsJSON(reason: r)
        default: .invalidParamsJSON(reason: "invalid remote command gate input")
        }
    }
    private static func fallbackWireHeaderKind(for method: String) -> String {
        if fallbackSubscriptionHeaderMethods.contains(method) { return "subscription" }
        if fallbackBareHeaderMethods.contains(method) { return "bare" }
        if fallbackRequestNoCidHeaderMethods.contains(method) { return "request_no_client_request_id" }
        return "command"
    }
    private static let fallbackSubscriptionHeaderMethods: Set<String> = [
        "resync_item", "subscribe_artifacts", "subscribe_attention", "subscribe_cards", "subscribe_fleet", "subscribe_fleet_summary",
        "subscribe_fleet_usage", "subscribe_host_status", "subscribe_inbox", "subscribe_memory", "subscribe_phones",
        "subscribe_preview_frames", "subscribe_project_clones", "subscribe_projects", "subscribe_providers",
        "subscribe_pull_request", "subscribe_pull_request_refreshes", "subscribe_settings", "subscribe_storage_cleanup",
        "subscribe_terminal", "subscribe_thread", "subscribe_thread_groups", "subscribe_usage", "subscribe_vcs_branch",
        "subscribe_vcs_status", "subscribe_workspace", "unsubscribe",
    ]
    private static let fallbackBareHeaderMethods: Set<String> = [
        "client_ping", "permission_guide_reply", "pong", "screen_tab_event", "screen_tab_favicon", "screen_tab_reply",
        "set_client_presence", "set_push", "terminal_input", "terminal_resize",
    ]
    private static let fallbackRequestNoCidHeaderMethods: Set<String> = [
        "checkpoint_redo", "checkpoint_restore", "desktop_screen_attach", "find_in_thread", "history_backfill",
        "live_view_input", "push_seal_key", "query_usage", "read_page", "subscribe_board", "unsubscribe_board",
        "vcs_commits", "vcs_diff", "vcs_diff_file_contents", "vcs_patch",
    ]
    private static let fallbackRequiredMachineMethods: Set<String> = [
        "get_machine_new_thread_options", "open_machine", "retry_machine", "set_machine_enabled", "set_machine_interest",
    ]
    private static let fallbackPhoneAllowedRemoteMethods: Set<String> = [
        "read_page", "history_backfill", "find_in_thread", "get_turn_item", "list_queued", "send_input", "start_thread",
        "stop_thread", "stop_held_turn", "stop_agents", "resolve_request", "answer_secret_request", "handoff_take_over",
        "open_secret_intake", "answer_secret_envelope", "secret_providers",
        "handoff_worktree", "resume_queue", "hold_queue", "edit_queued", "cancel_queued", "reorder_queued", "promote_to_steer",
        "change_thread", "rename_thread", "regenerate_thread_title", "archive_thread", "delete_thread", "settle_thread",
        "unsettle_thread", "snooze_thread", "unsnooze_thread", "set_auto_settle", "pin_thread", "unpin_thread",
        "reorder_pinned_thread", "set_thread_parent", "set_thread_project", "fork_thread", "merge_back", "create_side_chat", "pre_compact_fork",
        "retry_thread", "mark_read", "mark_read_many", "goal_control", "persistence_control", "create_asset_url", "stop_computer_use",
        "open_machine", "get_machine_new_thread_options", "set_machine_interest", "board_action", "list_bots", "query_usage",
        "subscribe_board", "unsubscribe_board", "subscribe_thread", "subscribe_terminal", "subscribe_workspace", "subscribe_pull_request",
        "subscribe_vcs_status", "subscribe_vcs_branch", "subscribe_preview_frames",
        "workspace_list_entries", "workspace_read_file", "workspace_write_file", "workspace_create_directory",
        "workspace_asset_url", "workspace_git_status", "workspace_search_entries", "workspace_search_contents",
        "get_thread_workspace_status", "restore_thread_workspace", "change_thread_workspace",
        "terminal_list", "terminal_open", "terminal_open_tui", "terminal_close", "terminal_clear", "terminal_restart",
        "terminal_input", "terminal_resize", "list_refs", "git_status", "vcs_commits", "vcs_diff", "vcs_diff_file_contents",
        "vcs_patch", "vcs_refresh_upstream", "git_run_action", "git_pull", "git_init", "git_apply_patch", "git_create_branch",
        "git_checkout_branch", "git_prepare_pull_request_thread", "publish_repository", "pull_request_list", "pull_request_search",
        "pull_request_get", "pull_request_capabilities", "pull_request_reviewer_candidates", "pull_request_label_candidates",
        "pull_request_base_candidates", "pull_request_milestone_candidates", "pull_request_assignee_candidates",
        "pull_request_check_log", "pull_request_workflow_runs", "pull_request_deployments", "pull_request_timeline",
        "pull_request_viewed_files", "pull_request_diff", "pull_request_diff_file_contents", "pull_request_linked_threads",
        "thread_pull_request", "watch_thread_pull_request", "pull_request_run_action", "pull_request_update",
        "pull_request_comment", "pull_request_update_comment", "pull_request_submit_review", "pull_request_reply_thread",
        "pull_request_set_thread_resolution", "pull_request_set_reaction", "pull_request_set_file_viewed",
        "pull_request_request_reviewers", "pull_request_set_milestone", "pull_request_set_assignees", "pull_request_set_labels",
        "issue_get", "issue_comments", "issue_search", "issue_write",
        "live_view_take_control", "live_view_release_control", "live_view_input", "live_view_navigate", "live_view_close_tab",
    ]
    private static let fallbackOptionalMachineMethods: Set<String> = fallbackPhoneAllowedRemoteMethods.union([
        "forge_providers", "rescan_global_skills", "remove_worktree", "artifact_list", "browse_directory", "create_directory",
        "update_settings", "refresh_providers", "memory_list_files", "computer_use_permissions", "update_bot",
        "subscribe_providers", "subscribe_settings", "subscribe_artifacts", "subscribe_memory", "subscribe_projects",
        "run_storage_cleanup", "subscribe_storage_cleanup", "provider_auth_logout", "provider_install_cancel", "provider_install_start",
        "upsert_mcp_server", "forge_github_app", "computer_use_install_driver", "list_computer_use_apps", "revoke_computer_use_app",
        "device_settings", "list_secrets", "create_secret", "rotate_secret", "revoke_secret", "fleet_routing",
        "create_bot", "archive_bot", "restore_bot", "delete_bot", "reset_bot_memory", "bot_channel", "slack_channel",
        "patch_mcp_server", "remove_mcp_server", "remove_global_skill", "provider_auth_start", "update_provider",
        "set_provider_instance", "delete_provider_instance",
        // Import from Codex reads a folder of the computer. Hosts refuse it to a phone (phone_policy.rs), and so does the rule above.
        "list_codex_threads", "import_codex_threads",
    ])
    private static let fallbackLocalOnlyMethods: Set<String> = [
        "client_ping", "list_bot_notes", "write_bot_notes", "read_appearance", "update_appearance", "update_project", "delete_project",
        "list_app_event_catalog", "create_attachment_upload_url", "proactive_action", "search_threads",
    ]
    private static let fallbackRemotePanelCommands: Set<String> = [
        "forge_providers", "git_apply_patch", "git_checkout_branch", "git_create_branch", "git_delete_branch", "git_init",
        "git_prepare_pull_request_thread", "git_run_action", "git_status", "issue_comments", "issue_get", "issue_search",
        "issue_write", "link_thread_pull_request", "publish_repository", "pull_request_assignee_candidates",
        "pull_request_base_candidates", "pull_request_capabilities", "pull_request_check_log", "pull_request_comment",
        "pull_request_deployments", "pull_request_diff", "pull_request_diff_file_contents", "pull_request_get",
        "pull_request_label_candidates", "pull_request_linked_threads", "pull_request_list", "pull_request_milestone_candidates",
        "pull_request_reply_thread", "pull_request_request_reviewers", "pull_request_reviewer_candidates", "pull_request_run_action",
        "pull_request_set_assignees", "pull_request_set_file_viewed", "pull_request_set_labels", "pull_request_set_milestone",
        "pull_request_set_reaction", "pull_request_set_thread_resolution", "pull_request_submit_review", "pull_request_timeline",
        "pull_request_update", "pull_request_update_comment", "pull_request_viewed_files", "pull_request_workflow_runs",
        "terminal_clear", "terminal_close", "terminal_list", "terminal_open", "terminal_open_tui", "terminal_restart",
        "thread_pull_request", "unlink_thread_pull_request", "watch_thread_pull_request", "workspace_asset_url",
        "workspace_git_status", "workspace_list_entries", "workspace_read_file", "workspace_search_contents",
        "workspace_search_entries", "workspace_write_file",
    ]
    private static let fallbackRemoteSettingsCommands: Set<String> = ["delete_provider_instance", "refresh_providers", "set_provider_instance", "update_settings"]
    private static let fallbackRemoteProviderSetupCommands: Set<String> = ["provider_auth_logout", "provider_install_cancel", "provider_install_start"]
    private static let fallbackRemoteProviderFlowCommands: Set<String> = [
        "accept_acp_registry_url_auth", "list_acp_registry_sessions", "prepare_acp_registry_agent", "provider_auth_cancel",
        "provider_auth_complete", "provider_auth_respond", "provider_auth_start", "provider_install_remove",
        "search_acp_registry", "uninstall_acp_registry_managed_binary", "update_provider",
    ]
    private static let fallbackRemoteBotCommands: Set<String> = [
        "archive_bot", "bot_channel", "create_bot", "delete_bot", "list_bots", "reset_bot_memory", "restore_bot", "slack_channel", "update_bot",
    ]
    private static let fallbackRemoteSkillsMcpCommands: Set<String> = ["patch_mcp_server", "remove_global_skill", "remove_mcp_server", "rescan_global_skills"]
    #endif
}
