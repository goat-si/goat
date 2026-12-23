import Foundation

/// Build 18 `B18-ILP-01`: `#6417` Inbox `from.host` origin attribution and canonical relay
/// deduplication across multi-host fleets (`packages/client-runtime/src/state/decisionInbox.ts`).
public struct InboxRelayOriginRecord: Sendable, Equatable {
    public let itemID: String
    public let transportEnvironmentID: String
    public let canonicalOwnerID: String
    public let fromHost: String?
    public let remoteMachineName: String?
    public let rawThreadID: String
    public let requestID: String
    public let isDirectToOwner: Bool
    public let isSynthesizedRemote: Bool
    public let canOperate: Bool
    /// The computer takes the answer only from its own GOAT window: a full access escalation, or a notice of Codex hooks.
    public let isOwnerOnly: Bool

    public init(
        itemID: String,
        transportEnvironmentID: String,
        canonicalOwnerID: String,
        fromHost: String?,
        remoteMachineName: String?,
        rawThreadID: String,
        requestID: String,
        isDirectToOwner: Bool,
        isSynthesizedRemote: Bool,
        canOperate: Bool = true,
        isOwnerOnly: Bool = false
    ) {
        self.itemID = itemID
        self.transportEnvironmentID = transportEnvironmentID
        self.canonicalOwnerID = canonicalOwnerID
        self.fromHost = fromHost
        self.remoteMachineName = remoteMachineName
        self.rawThreadID = rawThreadID
        self.requestID = requestID
        self.isDirectToOwner = isDirectToOwner
        self.isSynthesizedRemote = isSynthesizedRemote
        self.canOperate = canOperate
        self.isOwnerOnly = isOwnerOnly
    }
}

/// Per-`LiveGoatCoreClientFrames` weak-keyed origin store recording wire-level `from.host` /
/// `machine.nodeId` origin metadata without leaking across client lifetimes or unpair/re-pair cycles.
enum InboxRelayOriginRegistry {
    private final class FramesBox: NSObject {
        private static let maxItems = 1_024
        /// Keyed by `itemID`, then `transportEnvironmentID`.
        var originsByItemID: [String: [String: InboxRelayOriginRecord]] = [:]
        var itemOrder: [String] = []

        func record(_ origin: InboxRelayOriginRecord) {
            if originsByItemID[origin.itemID] == nil {
                itemOrder.append(origin.itemID)
            }
            var byTransport = originsByItemID[origin.itemID] ?? [:]
            byTransport[origin.transportEnvironmentID] = origin
            originsByItemID[origin.itemID] = byTransport
            if itemOrder.count > Self.maxItems {
                let evicted = itemOrder.removeFirst()
                originsByItemID.removeValue(forKey: evicted)
            }
        }

        func origins(for itemID: String) -> [InboxRelayOriginRecord] {
            Array(originsByItemID[itemID]?.values ?? Dictionary<String, InboxRelayOriginRecord>().values)
        }

        func clearTransport(_ environmentID: String) {
            for itemID in Array(originsByItemID.keys) {
                originsByItemID[itemID]?.removeValue(forKey: environmentID)
                if originsByItemID[itemID]?.isEmpty == true {
                    originsByItemID.removeValue(forKey: itemID)
                    itemOrder.removeAll { $0 == itemID }
                }
            }
        }

        func prune(itemID: String, keepingTransports activeTransports: Set<String>) {
            guard var byTransport = originsByItemID[itemID] else { return }
            byTransport = byTransport.filter { activeTransports.contains($0.key) }
            if byTransport.isEmpty {
                originsByItemID.removeValue(forKey: itemID)
                itemOrder.removeAll { $0 == itemID }
            } else {
                originsByItemID[itemID] = byTransport
            }
        }
    }

    private final class Store: @unchecked Sendable {
        private let lock = NSLock()
        private let boxes = NSMapTable<LiveGoatCoreClientFrames, FramesBox>.weakToStrongObjects()

        func record(_ origin: InboxRelayOriginRecord, on frames: LiveGoatCoreClientFrames) {
            lock.withLock {
                let box = boxes.object(forKey: frames) ?? {
                    let created = FramesBox()
                    boxes.setObject(created, forKey: frames)
                    return created
                }()
                box.record(origin)
            }
        }

        func clearTransport(_ environmentID: String, on frames: LiveGoatCoreClientFrames) {
            lock.withLock {
                boxes.object(forKey: frames)?.clearTransport(environmentID)
            }
        }

        func origins(for itemID: String, on frames: LiveGoatCoreClientFrames) -> [InboxRelayOriginRecord] {
            lock.withLock {
                boxes.object(forKey: frames)?.origins(for: itemID) ?? []
            }
        }

        func prune(itemID: String, keepingTransports active: Set<String>, on frames: LiveGoatCoreClientFrames) {
            lock.withLock {
                boxes.object(forKey: frames)?.prune(itemID: itemID, keepingTransports: active)
            }
        }
    }

    private static let store = Store()

    static func record(_ origin: InboxRelayOriginRecord, on frames: LiveGoatCoreClientFrames) {
        store.record(origin, on: frames)
    }

    static func clearTransport(_ environmentID: String, on frames: LiveGoatCoreClientFrames) {
        store.clearTransport(environmentID, on: frames)
    }

    static func origins(for itemID: String, on frames: LiveGoatCoreClientFrames) -> [InboxRelayOriginRecord] {
        store.origins(for: itemID, on: frames)
    }

    /// Selects the preferred live origin for `itemID` among transports that currently still carry
    /// `itemID` in `frames.liveInboxItems(environmentID:)` and (when `connectedTransports` is non-nil)
    /// are currently connected.
    static func preferredLiveOrigin(
        for itemID: String,
        on frames: LiveGoatCoreClientFrames,
        connectedTransports: Set<String>? = nil
    ) -> InboxRelayOriginRecord? {
        let all = store.origins(for: itemID, on: frames)
        guard !all.isEmpty else { return nil }

        // Reconcile against live `inboxByEnv` so removed items / disconnected transports never linger.
        var activeTransports = Set<String>()
        var liveCandidates: [InboxRelayOriginRecord] = []
        for candidate in all {
            let stillInFeed = frames.liveInboxItems(environmentID: candidate.transportEnvironmentID)
                .contains(where: { $0.id == itemID })
            if stillInFeed {
                activeTransports.insert(candidate.transportEnvironmentID)
                if let connectedTransports, !connectedTransports.contains(candidate.transportEnvironmentID) {
                    continue
                }
                liveCandidates.append(candidate)
            }
        }
        store.prune(itemID: itemID, keepingTransports: activeTransports, on: frames)

        let pool = liveCandidates.isEmpty
            ? all.filter { candidate in
                guard activeTransports.contains(candidate.transportEnvironmentID) else { return false }
                return connectedTransports?.contains(candidate.transportEnvironmentID) ?? true
            }
            : liveCandidates

        return pool.min { lhs, rhs in
            if lhs.isDirectToOwner != rhs.isDirectToOwner {
                return lhs.isDirectToOwner
            }
            if lhs.canOperate != rhs.canOperate {
                return lhs.canOperate
            }
            if lhs.isSynthesizedRemote != rhs.isSynthesizedRemote {
                return !lhs.isSynthesizedRemote
            }
            return lhs.transportEnvironmentID < rhs.transportEnvironmentID
        }
    }
}

/// Extracts remote origin host and display label from `HostFrame::Inbox` item fields,
/// honoring ONLY `machine.nodeId` (Hub card projection) and `from.host` (RN `#6417` durable/forwarded
/// decision attribution). Never treats `from.environmentId` as a remote host (`decisionInbox.ts:212-217`).
func inboxExtractRemoteHost(
    fromObj: [String: Any]?,
    machineObj: [String: Any]?,
    environmentID: String
) -> (remoteHost: String?, remoteName: String?) {
    let machineNode = (machineObj?["nodeId"] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .nilIfEmptyRelay
    let machineName = (machineObj?["name"] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .nilIfEmptyRelay
    let fromHost = (fromObj?["host"] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .nilIfEmptyRelay
    let fromHostLabel = (fromObj?["hostLabel"] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .nilIfEmptyRelay

    let candidate = machineNode ?? fromHost
    guard let candidate, candidate != environmentID else {
        return (nil, machineName)
    }
    let name = machineName ?? fromHostLabel ?? fromHost ?? candidate
    return (candidate, name)
}

/// Encodes a hub-scoped `goat2-remote:<encodedNode>:<rawThreadId>` thread identifier matching
/// RN `encodeRemoteMachineThreadId` (`packages/shared/src/threadIdentity.ts:11`) and iOS
/// `parseRemoteThreadPrefix` (`LiveGoatCoreClient+ThreadHistoryPagination.swift:32`).
public func inboxEncodeRemoteMachineThreadID(nodeID: String, rawThreadID: String) -> String {
    let encodedNode = nodeID.replacingOccurrences(of: "%", with: "%25")
        .replacingOccurrences(of: ":", with: "%3A")
    return "goat2-remote:\(encodedNode):\(rawThreadID)"
}

/// Decodes `goat2-remote:<encodedNode>:<rawThreadId>`, `remote:<node>:<raw>`, or `machine:<node>:<raw>`
/// from a raw or host-scoped thread ID.
public func inboxDecodeRemoteThreadComponents(from threadID: String) -> (nodeID: String, rawThreadID: String)? {
    let raw = HostScopedThreadID.rawThreadID(from: threadID)
        .trimmingCharacters(in: .whitespacesAndNewlines)
    if raw.hasPrefix("goat2-remote:") {
        let rest = raw.dropFirst("goat2-remote:".count)
        if let sep = rest.firstIndex(of: ":"), rest.index(after: sep) < rest.endIndex {
            let encodedNode = String(rest[..<sep])
            let decodedNode = (encodedNode.removingPercentEncoding ?? encodedNode)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let inner = String(rest[rest.index(after: sep)...])
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if !decodedNode.isEmpty, !inner.isEmpty {
                return (decodedNode, inner)
            }
        }
    }
    for prefix in ["remote:", "machine:"] where raw.hasPrefix(prefix) {
        let rest = raw.dropFirst(prefix.count)
        if let sep = rest.firstIndex(of: ":"), rest.index(after: sep) < rest.endIndex {
            let node = String(rest[..<sep]).trimmingCharacters(in: .whitespacesAndNewlines)
            let inner = String(rest[rest.index(after: sep)...]).trimmingCharacters(in: .whitespacesAndNewlines)
            if !node.isEmpty, !inner.isEmpty {
                return (node, inner)
            }
        }
    }
    return nil
}

/// Canonical `#6417` Inbox fan-in deduplication (`packages/client-runtime/src/state/decisionInbox.ts`):
/// - Direct canonical-owner live requests beat Hub-forwarded synthesized (`:remote-`) card projections
///   for the same `(canonicalOwner, rawThreadId)`, while preserving multiple distinct live requests
///   on the same thread AND preserving synthesized remote pending requests alongside Hub-relayed
///   durable decisions on remote-only threads.
/// - Multi-Hub relays for the same `(canonicalOwner, rawThreadId)` or durable `(canonicalOwner, id)`
///   deterministically select one canonical entry regardless of arrival order.
public func inboxDeduplicateRelayedItems(
    _ items: [InboxDecisionItem],
    machines: [MachineSummary] = [],
    nodeAliases: [String: String] = [:]
) -> [InboxDecisionItem] {
    guard items.count > 1 else { return items }

    struct CanonEntry {
        let item: InboxDecisionItem
        let index: Int
        let ownerID: String
        let rawThreadID: String
        let isSynthesized: Bool
        let isDirect: Bool
        let transportID: String

        func isPreferred(over other: CanonEntry) -> Bool {
            if item.canOperate != other.item.canOperate {
                return item.canOperate
            }
            if isSynthesized != other.isSynthesized {
                return !isSynthesized
            }
            if isDirect != other.isDirect {
                return isDirect
            }
            if transportID != other.transportID {
                return transportID < other.transportID
            }
            return item.id < other.item.id
        }
    }

    let entries: [CanonEntry] = items.enumerated().map { index, item in
        let decodedRemote = inboxDecodeRemoteThreadComponents(from: item.threadID)
        let scopedEnv = HostScopedThreadID.environmentID(from: item.threadID)
        let rawOwner = decodedRemote?.nodeID ?? item.machineID
        let canonicalOwner = nodeAliases[rawOwner] ?? rawOwner
        let rawThread = decodedRemote?.rawThreadID
            ?? HostScopedThreadID.rawThreadID(from: item.threadID).trimmingCharacters(in: .whitespacesAndNewlines)
        let synthesized = item.id.contains(":remote-")
        // An item is Hub-relayed (non-direct) when its threadID carries a `goat2-remote:`/`remote:`/`machine:`
        // prefix, or when its scoped transport environment differs from its canonical owner, or when synthesized.
        let isHubRelayed = synthesized
            || decodedRemote != nil
            || (scopedEnv != nil && scopedEnv != canonicalOwner && scopedEnv != rawOwner)
        let direct = !isHubRelayed && item.canOperate
        let transport = scopedEnv ?? item.machineID
        return CanonEntry(
            item: item,
            index: index,
            ownerID: canonicalOwner,
            rawThreadID: rawThread,
            isSynthesized: synthesized,
            isDirect: direct,
            transportID: transport
        )
    }

    // Pass 1: threads that have authoritative DIRECT-owner live items (RN `decisionInbox.ts:682-691, 777-805`).
    // Requiring `entry.isDirect` ensures a Hub-relayed durable decision on a remote-only thread never
    // drops a synthesized pending approval on that same remote thread.
    var directLiveOwnerThreads: Set<String> = []
    for entry in entries where entry.isDirect && !entry.isSynthesized && entry.item.canOperate && !entry.rawThreadID.isEmpty {
        directLiveOwnerThreads.insert("\(entry.ownerID)\u{1F}\(entry.rawThreadID)")
    }

    // Pass 2: deduplicate by canonical key with deterministic precedence.
    var bestByKey: [String: CanonEntry] = [:]
    for entry in entries {
        let threadKey = "\(entry.ownerID)\u{1F}\(entry.rawThreadID)"
        if entry.isSynthesized && directLiveOwnerThreads.contains(threadKey) {
            // Direct owner's live items supersede Hub-forwarded synthesized card projections.
            continue
        }
        let dedupKey = canonicalDedupKey(
            item: entry.item,
            ownerID: entry.ownerID,
            rawThreadID: entry.rawThreadID,
            isSynthesized: entry.isSynthesized
        )
        if let existing = bestByKey[dedupKey] {
            if entry.isPreferred(over: existing) {
                bestByKey[dedupKey] = entry
            }
        } else {
            bestByKey[dedupKey] = entry
        }
    }

    // Preserve deterministic order matching the winning entries' original positions.
    return bestByKey.values
        .sorted { lhs, rhs in
            if lhs.index != rhs.index { return lhs.index < rhs.index }
            return lhs.item.id < rhs.item.id
        }
        .map(\.item)
}

private func canonicalDedupKey(
    item: InboxDecisionItem,
    ownerID: String,
    rawThreadID: String,
    isSynthesized: Bool
) -> String {
    if isSynthesized {
        return "synth\u{1F}\(ownerID)\u{1F}\(rawThreadID)\u{1F}\(inboxKindID(item.kind))"
    }
    if item.kind == .decision {
        return "decision\u{1F}\(ownerID)\u{1F}\(item.id)"
    }
    let requestKey = canonicalRequestSuffix(from: item.id, rawThreadID: rawThreadID)
    return "req\u{1F}\(inboxKindID(item.kind))\u{1F}\(ownerID)\u{1F}\(rawThreadID)\u{1F}\(requestKey)"
}

private func canonicalRequestSuffix(from itemID: String, rawThreadID: String) -> String {
    for prefix in ["pending:", "decision:"] where itemID.hasPrefix(prefix) {
        let fullPrefix = "\(prefix)\(rawThreadID):"
        if !rawThreadID.isEmpty, itemID.hasPrefix(fullPrefix), itemID.count > fullPrefix.count {
            return String(itemID.dropFirst(fullPrefix.count))
        }
        let rest = itemID.dropFirst(prefix.count)
        if let sep = rest.lastIndex(of: ":"), rest.index(after: sep) < rest.endIndex {
            return String(rest[rest.index(after: sep)...])
        }
    }
    return itemID
}

private extension String {
    var nilIfEmptyRelay: String? { isEmpty ? nil : self }
}
