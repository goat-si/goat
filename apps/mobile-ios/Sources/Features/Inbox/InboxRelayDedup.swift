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

    public init(
        itemID: String,
        transportEnvironmentID: String,
        canonicalOwnerID: String,
        fromHost: String?,
        remoteMachineName: String?,
        rawThreadID: String,
        requestID: String,
        isDirectToOwner: Bool,
        isSynthesizedRemote: Bool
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
    }
}

/// Thread-safe bounded registry recording wire-level `from.host` / `machine.nodeId` origin
/// metadata and `nodeId -> environmentId` canonical aliases observed on `HostFrame::Inbox`.
public enum InboxRelayOriginRegistry {
    private final class Store: @unchecked Sendable {
        private static let maxItems = 1_024
        private static let maxAliases = 256
        private let lock = NSLock()
        /// Keyed by `itemID`, storing per-transport observations so direct-owner beats hub-relay
        /// and multi-hub relays choose one deterministic transport by sorted `transportEnvironmentID`.
        private var originsByItemID: [String: [String: InboxRelayOriginRecord]] = [:]
        private var itemOrder: [String] = []
        private var nodeToEnv: [String: String] = [:]
        private var aliasOrder: [String] = []

        func registerAlias(nodeID: String, environmentID: String) {
            let trimmedNode = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
            let trimmedEnv = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmedNode.isEmpty, !trimmedEnv.isEmpty, trimmedNode != trimmedEnv else { return }
            lock.withLock {
                if nodeToEnv[trimmedNode] == nil {
                    aliasOrder.append(trimmedNode)
                }
                nodeToEnv[trimmedNode] = trimmedEnv
                if aliasOrder.count > Self.maxAliases {
                    let evicted = aliasOrder.removeFirst()
                    nodeToEnv.removeValue(forKey: evicted)
                }
            }
        }

        func canonicalOwnerID(for rawID: String) -> String {
            let trimmed = rawID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { return rawID }
            return lock.withLock { nodeToEnv[trimmed] ?? trimmed }
        }

        func record(_ origin: InboxRelayOriginRecord) {
            lock.withLock {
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
        }

        func clearTransport(_ environmentID: String) {
            lock.withLock {
                for itemID in Array(originsByItemID.keys) {
                    originsByItemID[itemID]?.removeValue(forKey: environmentID)
                    if originsByItemID[itemID]?.isEmpty == true {
                        originsByItemID.removeValue(forKey: itemID)
                        itemOrder.removeAll { $0 == itemID }
                    }
                }
            }
        }

        func preferredOrigin(for itemID: String) -> InboxRelayOriginRecord? {
            lock.withLock {
                guard let candidates = originsByItemID[itemID], !candidates.isEmpty else {
                    return nil
                }
                return candidates.values.min { lhs, rhs in
                    if lhs.isDirectToOwner != rhs.isDirectToOwner {
                        return lhs.isDirectToOwner
                    }
                    if lhs.isSynthesizedRemote != rhs.isSynthesizedRemote {
                        return !lhs.isSynthesizedRemote
                    }
                    return lhs.transportEnvironmentID < rhs.transportEnvironmentID
                }
            }
        }

        func reset() {
            lock.withLock {
                originsByItemID.removeAll()
                itemOrder.removeAll()
                nodeToEnv.removeAll()
                aliasOrder.removeAll()
            }
        }
    }

    private static let store = Store()

    public static func registerNodeAlias(nodeID: String, environmentID: String) {
        store.registerAlias(nodeID: nodeID, environmentID: environmentID)
    }

    public static func canonicalOwnerID(for rawID: String) -> String {
        store.canonicalOwnerID(for: rawID)
    }

    public static func record(_ origin: InboxRelayOriginRecord) {
        store.record(origin)
    }

    public static func clearTransport(_ environmentID: String) {
        store.clearTransport(environmentID)
    }

    public static func preferredOrigin(for itemID: String) -> InboxRelayOriginRecord? {
        store.preferredOrigin(for: itemID)
    }

    public static func resetForTesting() {
        store.reset()
    }
}

/// Extracts remote origin host and display label from `HostFrame::Inbox` item fields,
/// honoring both `machine.nodeId` (Hub card projection) and `from.host` (RN `#6417` durable/forwarded
/// decision attribution).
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
    let fromEnv = (fromObj?["environmentId"] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .nilIfEmptyRelay
    let fromHostLabel = (fromObj?["hostLabel"] as? String)?
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .nilIfEmptyRelay

    let candidate = machineNode ?? fromHost ?? fromEnv
    guard let candidate, candidate != environmentID else {
        return (nil, machineName)
    }
    let name = machineName ?? fromHostLabel ?? fromHost ?? candidate
    return (candidate, name)
}

/// Canonical `#6417` Inbox fan-in deduplication (`packages/client-runtime/src/state/decisionInbox.ts`):
/// - Direct canonical-owner live requests beat Hub-forwarded synthesized (`:remote-`) card projections
///   for the same `(canonicalOwner, rawThreadId)`, while preserving multiple distinct live requests
///   on the same thread.
/// - Multi-Hub relays for the same `(canonicalOwner, rawThreadId)` or durable `(canonicalOwner, id)`
///   deterministically select one canonical entry regardless of arrival order.
public func inboxDeduplicateRelayedItems(
    _ items: [InboxDecisionItem],
    machines: [MachineSummary] = []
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
        let origin = InboxRelayOriginRegistry.preferredOrigin(for: item.id)
        let ownerSource = origin?.canonicalOwnerID.nilIfEmptyRelay ?? item.machineID
        let canonicalOwner = InboxRelayOriginRegistry.canonicalOwnerID(for: ownerSource)
        let rawThread = canonicalRawThreadID(from: origin?.rawThreadID.nilIfEmptyRelay ?? item.threadID)
        let synthesized = item.id.contains(":remote-") || (origin?.isSynthesizedRemote == true)
        let direct = origin?.isDirectToOwner ?? (!synthesized && item.canOperate)
        let transport = origin?.transportEnvironmentID ?? item.machineID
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

    // Pass 1: threads that already have authoritative live items from the canonical owner.
    var liveOwnerThreads: Set<String> = []
    for entry in entries where !entry.isSynthesized && entry.item.canOperate && !entry.rawThreadID.isEmpty {
        liveOwnerThreads.insert("\(entry.ownerID)\u{1F}\(entry.rawThreadID)")
    }

    // Pass 2: deduplicate by canonical key with deterministic precedence.
    var bestByKey: [String: CanonEntry] = [:]
    for entry in entries {
        let threadKey = "\(entry.ownerID)\u{1F}\(entry.rawThreadID)"
        if entry.isSynthesized && liveOwnerThreads.contains(threadKey) {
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

private func canonicalRawThreadID(from threadID: String) -> String {
    let raw = HostScopedThreadID.rawThreadID(from: threadID)
        .trimmingCharacters(in: .whitespacesAndNewlines)
    // Decode RN `encodeRemoteMachineThreadId` prefix forms (`remote:<nodeId>:<threadId>` / `machine:<nodeId>:<threadId>`).
    for prefix in ["remote:", "machine:"] where raw.hasPrefix(prefix) {
        let rest = raw.dropFirst(prefix.count)
        if let sep = rest.firstIndex(of: ":"), rest.index(after: sep) < rest.endIndex {
            return String(rest[rest.index(after: sep)...])
        }
    }
    return raw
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
    let requestKey = canonicalRequestSuffix(from: item.id)
    return "req\u{1F}\(inboxKindID(item.kind))\u{1F}\(ownerID)\u{1F}\(rawThreadID)\u{1F}\(requestKey)"
}

private func canonicalRequestSuffix(from itemID: String) -> String {
    for prefix in ["pending:", "decision:"] where itemID.hasPrefix(prefix) {
        let rest = itemID.dropFirst(prefix.count)
        if let sep = rest.firstIndex(of: ":"), rest.index(after: sep) < rest.endIndex {
            return String(rest[rest.index(after: sep)...])
        }
    }
    return itemID
}

private extension String {
    var nilIfEmptyRelay: String? { isEmpty ? nil : self }
}
