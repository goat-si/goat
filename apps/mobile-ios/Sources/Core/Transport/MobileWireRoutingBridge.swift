import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - RS-9 Mobile Wire Routing Bridge (`mobile_wire_ffi`)

enum MobileWireRoutingError: Error, Equatable, Sendable {
    case invalidHostEnvironmentID
    case conflatedPenNodeID
    case invalidPenNodeID
    case invalidMachineName
    case invalidPoolOwner(reason: String)
    case poolOwnerNotReady(phase: String)
    case invalidRoutePath
    case noReachableTransport
    case routeNotProxyable
}

struct MobileWirePairedHost: Equatable, Sendable {
    let environmentID: String
    let penNodeID: String?
    let displayName: String?
}

struct MobileWirePoolOwnerView: Equatable, Sendable {
    let v: UInt32
    let clusterID: String
    let nodeID: String
    let generation: UInt64
    let rosterRevision: UInt64
    let phase: String
    let hubManaged: Bool
    let rosterBotIDs: [String]
}

struct MobileWireExpectedPoolOwner: Equatable, Sendable {
    let clusterID: String
    let nodeID: String
    let generation: UInt64
    let rosterRevision: UInt64
    let wireJSON: String
}

struct MobileWirePenHttpTarget: Equatable, Sendable {
    let transportEnvID: String
    let resolvedPath: String
    let machineQueryNodeID: String?
    let isRelayed: Bool
}

/// Thin Swift facade over Rust `LANE-RS-9` `mobile_wire_ffi` routing exports
/// (`wire_resolve_machine_ref`, `wire_resolve_expected_pool_owner`, `wire_resolve_pen_http_target`,
/// `wire_resolve_pen_relays`, and ID-space validators).
enum MobileWireRoutingBridge {
    static func isValidPenNodeID(_ raw: String) -> Bool {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireIsValidPenNodeId(raw: raw)
        #else
        let bytes = raw.utf8
        guard bytes.count == 26 else { return false }
        return bytes.allSatisfy { ($0 >= 0x61 && $0 <= 0x7A) || ($0 >= 0x32 && $0 <= 0x37) }
        #endif
    }

    static func isValidHostEnvironmentID(_ raw: String) -> Bool {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireIsValidHostEnvironmentId(raw: raw)
        #else
        let bytes = Array(raw.utf8)
        guard !bytes.isEmpty, bytes.count <= 256, !isValidPenNodeID(raw) else { return false }
        for (idx, b) in bytes.enumerated() {
            let isAlnum = (b >= 0x30 && b <= 0x39) || (b >= 0x41 && b <= 0x5A) || (b >= 0x61 && b <= 0x7A)
            let isSep = idx > 0 && (b == 0x2E || b == 0x5F || b == 0x2D)
            if !isAlnum && !isSep { return false }
        }
        return true
        #endif
    }

    static func resolveWireMachineRef(
        targetEnvID: String,
        pairedHosts: [MobileWirePairedHost]
    ) throws -> RemoteMachineWireTarget {
        #if canImport(GoatClientCore)
        do {
            let ffiHosts = pairedHosts.map {
                FfiWirePairedHost(environmentId: $0.environmentID, penNodeId: $0.penNodeID, displayName: $0.displayName)
            }
            let ref = try GoatClientCore.wireResolveMachineRef(targetEnvId: targetEnvID, pairedHosts: ffiHosts)
            return RemoteMachineWireTarget(nodeID: ref.nodeId, name: ref.name)
        } catch let err as FfiMobileWireError {
            throw mapWireError(err)
        }
        #else
        let trimmed = targetEnvID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(trimmed) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(trimmed) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        let display = pairedHosts.first(where: { $0.environmentID.trimmingCharacters(in: .whitespacesAndNewlines) == trimmed })?
            .displayName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let name = (display?.isEmpty == false) ? display! : trimmed
        return RemoteMachineWireTarget(nodeID: trimmed, name: name)
        #endif
    }

    static func resolveExpectedPoolOwner(
        targetEnvID: String,
        threadKind: String,
        botID: String? = nil,
        poolOwner: MobileWirePoolOwnerView?
    ) throws -> MobileWireExpectedPoolOwner? {
        #if canImport(GoatClientCore)
        do {
            let ffiOwner = poolOwner.map {
                FfiWirePoolOwnerView(
                    v: $0.v,
                    clusterId: $0.clusterID,
                    nodeId: $0.nodeID,
                    generation: $0.generation,
                    rosterRevision: $0.rosterRevision,
                    phase: $0.phase,
                    hubManaged: $0.hubManaged,
                    rosterBotIds: $0.rosterBotIDs
                )
            }
            guard let resolved = try GoatClientCore.wireResolveExpectedPoolOwner(
                targetEnvId: targetEnvID,
                threadKind: threadKind,
                botId: botID,
                poolOwner: ffiOwner
            ) else {
                return nil
            }
            return MobileWireExpectedPoolOwner(
                clusterID: resolved.clusterId,
                nodeID: resolved.nodeId,
                generation: resolved.generation,
                rosterRevision: resolved.rosterRevision,
                wireJSON: resolved.wireJson
            )
        } catch let err as FfiMobileWireError {
            throw mapWireError(err)
        }
        #else
        let target = targetEnvID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(target) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(target) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        guard threadKind.trimmingCharacters(in: .whitespacesAndNewlines) == "bot",
              let owner = poolOwner, owner.hubManaged else {
            return nil
        }
        let ownerNode = owner.nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(ownerNode) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(ownerNode) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        let clusterID = owner.clusterID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isValidHostEnvironmentID(clusterID) else {
            throw MobileWireRoutingError.invalidPoolOwner(reason: "invalid clusterId")
        }
        guard owner.v == 1 else {
            throw MobileWireRoutingError.invalidPoolOwner(reason: "unsupported pool owner version \(owner.v)")
        }
        guard owner.generation > 0, owner.rosterRevision > 0 else {
            throw MobileWireRoutingError.invalidPoolOwner(reason: "generation and rosterRevision must be >= 1")
        }
        guard ownerNode == target else { return nil }
        let phase = owner.phase.trimmingCharacters(in: .whitespacesAndNewlines)
        guard phase == "ready" else { throw MobileWireRoutingError.poolOwnerNotReady(phase: phase) }
        if let botID = botID?.trimmingCharacters(in: .whitespacesAndNewlines),
           !botID.isEmpty,
           !owner.rosterBotIDs.isEmpty,
           !owner.rosterBotIDs.contains(botID) {
            return nil
        }
        let wireJSON = LiveGoatCoreClientProjections.encodeJSON([
            "clusterId": clusterID,
            "nodeId": ownerNode,
            "generation": String(owner.generation),
            "rosterRevision": String(owner.rosterRevision),
        ])
        return MobileWireExpectedPoolOwner(
            clusterID: clusterID,
            nodeID: ownerNode,
            generation: owner.generation,
            rosterRevision: owner.rosterRevision,
            wireJSON: wireJSON
        )
        #endif
    }

    static func resolvePenHttpTarget(
        targetEnvID: String,
        routePath: String,
        pairedHosts: [MobileWirePairedHost],
        fleetHub: String?
    ) throws -> MobileWirePenHttpTarget {
        #if canImport(GoatClientCore)
        do {
            let ffiHosts = pairedHosts.map {
                FfiWirePairedHost(environmentId: $0.environmentID, penNodeId: $0.penNodeID, displayName: $0.displayName)
            }
            let target = try GoatClientCore.wireResolvePenHttpTarget(
                targetEnvId: targetEnvID,
                routePath: routePath,
                pairedHosts: ffiHosts,
                fleetHub: fleetHub
            )
            return MobileWirePenHttpTarget(
                transportEnvID: target.transportEnvId,
                resolvedPath: target.resolvedPath,
                machineQueryNodeID: target.machineQueryNodeId,
                isRelayed: target.isRelayed
            )
        } catch let err as FfiMobileWireError {
            throw mapWireError(err)
        }
        #else
        let target = targetEnvID.trimmingCharacters(in: .whitespacesAndNewlines)
        if isValidPenNodeID(target) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(target) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        guard routePath.hasPrefix("/"),
              !routePath.contains("://"),
              !routePath.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else {
            throw MobileWireRoutingError.invalidRoutePath
        }
        if pairedHosts.contains(where: { $0.environmentID.trimmingCharacters(in: .whitespacesAndNewlines) == target }) {
            return MobileWirePenHttpTarget(
                transportEnvID: target,
                resolvedPath: routePath,
                machineQueryNodeID: nil,
                isRelayed: false
            )
        }
        guard let rawHub = fleetHub?.trimmingCharacters(in: .whitespacesAndNewlines), !rawHub.isEmpty else {
            throw MobileWireRoutingError.noReachableTransport
        }
        if isValidPenNodeID(rawHub) { throw MobileWireRoutingError.conflatedPenNodeID }
        guard isValidHostEnvironmentID(rawHub) else { throw MobileWireRoutingError.invalidHostEnvironmentID }
        if rawHub == target {
            return MobileWirePenHttpTarget(
                transportEnvID: rawHub,
                resolvedPath: routePath,
                machineQueryNodeID: nil,
                isRelayed: false
            )
        }
        let pathOnly = String(routePath.split(separator: "?", maxSplits: 1).first ?? Substring(routePath))
        let segments = pathOnly.split(separator: "/").map(String.init)
        let proxyable = (segments.count == 4 && segments[0] == "api" && segments[1] == "bots" && segments[2] == "avatars")
            || (segments.count == 3 && segments[0] == "api" && segments[1] == "media-gen" && (segments[2] == "generate-image" || segments[2] == "library"))
            || (segments.count == 4 && segments[0] == "api" && segments[1] == "media-gen" && segments[2] == "file")
            || (segments.count >= 3 && segments[0] == "api" && segments[1] == "bots" && segments[2] == "connectors")
        guard proxyable else { throw MobileWireRoutingError.routeNotProxyable }
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_.~"))
        let encoded = target.addingPercentEncoding(withAllowedCharacters: allowed) ?? target
        let parts = routePath.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
        let beforeFrag = String(parts[0])
        let fragSuffix = parts.count > 1 ? "#\(parts[1])" : ""
        let resolved: String
        if let qIdx = beforeFrag.firstIndex(of: "?") {
            let base = String(beforeFrag[..<qIdx])
            let query = String(beforeFrag[beforeFrag.index(after: qIdx)...])
            let kept = query.split(separator: "&").filter { !$0.isEmpty && $0.split(separator: "=", maxSplits: 1).first != "machine" }.map(String.init)
            resolved = kept.isEmpty ? "\(base)?machine=\(encoded)" : "\(base)?\((kept + ["machine=\(encoded)"]).joined(separator: "&"))"
        } else {
            resolved = "\(beforeFrag)?machine=\(encoded)"
        }
        return MobileWirePenHttpTarget(
            transportEnvID: rawHub,
            resolvedPath: resolved + fragSuffix,
            machineQueryNodeID: target,
            isRelayed: true
        )
        #endif
    }

    static func resolvePenRelays(
        relays: [String],
        directEndpoints: [String],
        defaultRelays: [String]
    ) -> [String] {
        #if canImport(GoatClientCore)
        return GoatClientCore.wireResolvePenRelays(
            relays: relays,
            directEndpoints: directEndpoints,
            defaultRelays: defaultRelays
        )
        #else
        let clean: ([String]) -> [String] = { items in
            items.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        }
        let explicit = clean(relays)
        if !explicit.isEmpty { return explicit }
        if directEndpoints.contains(where: { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) {
            return []
        }
        return clean(defaultRelays)
        #endif
    }

    #if canImport(GoatClientCore)
    private static func mapWireError(_ error: FfiMobileWireError) -> MobileWireRoutingError {
        switch error {
        case .InvalidHostEnvironmentId: return .invalidHostEnvironmentID
        case .ConflatedPenNodeId: return .conflatedPenNodeID
        case .InvalidPenNodeId: return .invalidPenNodeID
        case .InvalidMachineName: return .invalidMachineName
        case .InvalidPoolOwner(let reason): return .invalidPoolOwner(reason: reason)
        case .PoolOwnerNotReady(let phase): return .poolOwnerNotReady(phase: phase)
        case .InvalidRoutePath: return .invalidRoutePath
        case .NoReachableTransport: return .noReachableTransport
        case .RouteNotProxyable: return .routeNotProxyable
        default: return .invalidHostEnvironmentID
        }
    }
    #endif
}
