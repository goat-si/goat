import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// The Inbox lists of every paired computer. The shared core joins them and says where an answer goes. The app keeps each
// computer's cards, and draws the one a row names by its computer and its item.

/// A card's request as the core looks it up. The whole reference travels as the "decision id" of the client calls. A plain id
/// stays a plain id.
struct InboxAnswerRef: Equatable {
    var wanted: FfiInboxRequestRef
    /// The request that was read from its thread and is on screen.
    var loadedRequestID: String?

    private static let separator = "\u{1F}"

    init(environmentID: String? = nil, threadID: String? = nil, itemID: String? = nil, requestID: String? = nil, loadedRequestID: String? = nil) {
        wanted = FfiInboxRequestRef(environmentId: environmentID, threadId: threadID, itemId: itemID, requestId: requestID)
        self.loadedRequestID = loadedRequestID
    }

    /// The item as its computer lists it.
    init(_ item: InboxDecisionItem, requestID: String? = nil, loadedRequestID: String? = nil) {
        let thread = HostScopedThreadID.rawThreadID(from: item.threadID)
        self.init(
            environmentID: HostScopedThreadID.environmentID(from: item.threadID) ?? item.machineID,
            // A card without a thread carries its item id there.
            threadID: thread == item.id ? nil : thread, itemID: item.id, requestID: requestID, loadedRequestID: loadedRequestID
        )
    }

    init(decisionID: String) {
        let parts = decisionID.components(separatedBy: Self.separator).map { $0.isEmpty ? nil : $0 }
        if parts.count == 5 {
            self.init(environmentID: parts[0], threadID: parts[1], itemID: parts[2], requestID: parts[3], loadedRequestID: parts[4])
        } else {
            self.init(itemID: decisionID)
        }
    }

    var decisionID: String {
        [wanted.environmentId, wanted.threadId, wanted.itemId, wanted.requestId, loadedRequestID].map { $0 ?? "" }.joined(separator: Self.separator)
    }
}

extension InboxAnswerRef {
    /// The id for an answer from a notification, which names the request, or from a watch, which names the Inbox item. Only
    /// the live client knows computers and threads.
    static func decisionID(
        environmentID: String?, threadID: String?, requestID: String? = nil, itemID: String? = nil, for client: any GoatCoreClientProtocol
    ) async -> String {
        guard await LiveGoatCoreClient.resolveLiveClient(from: client) != nil, let threadID, !threadID.isEmpty else {
            return requestID ?? itemID ?? ""
        }
        return InboxAnswerRef(
            environmentID: HostScopedThreadID.environmentID(from: threadID) ?? environmentID,
            threadID: HostScopedThreadID.rawThreadID(from: threadID), itemID: itemID, requestID: requestID
        ).decisionID
    }
}

typealias InboxPairedComputer = (environmentID: String, nodeID: String, name: String, isConnected: Bool)

extension LiveGoatCoreClientFrames {
    /// Hands a whole list to the core. nil when the core cannot read it: the last list stays then.
    func applyInboxList(_ items: [[String: Any]], environmentID: String) -> FfiInboxListReport? {
        let wire = items.map { coreInboxItem($0, environmentID: environmentID) }
        guard let data = try? JSONSerialization.data(withJSONObject: wire) else { return nil }
        do {
            return try inboxFleet.applyList(environmentId: environmentID, itemsJson: String(decoding: data, as: UTF8.self))
        } catch {
            GoatCoreLog.error("Inbox list refused env=\(environmentID): \(error)")
            return nil
        }
    }

    /// The core reads the asking computer from "machine" and a shortened copy from "truncated". Older computers write
    /// "from.host" and "clamped". A computer that names itself lists its own request.
    private func coreInboxItem(_ wire: [String: Any], environmentID: String) -> [String: Any] {
        var item = wire
        let remote = inboxExtractRemoteHost(
            fromObj: wire["from"] as? [String: Any], machineObj: wire["machine"] as? [String: Any], environmentID: environmentID
        )
        item["machine"] = nil
        if let node = remote.remoteHost, catalog.transportEnvironmentID(forLocalNodeID: node) != environmentID {
            item["machine"] = ["nodeId": node, "name": remote.remoteName ?? node]
            lock.withLock { _ = inboxHubNodeIDs.insert(node) }
        }
        if wire["clamped"] as? Bool == true { item["truncated"] = true }
        return item
    }

    /// The core's lists with the computers as they are paired and connected now. Every lookup starts here, so a computer that went
    /// away or came back a moment ago counts as such. The client's lock must not be held.
    var currentInboxFleet: InboxFleetHandle {
        guard let paired = inboxComputers?() else { return inboxFleet }
        // A computer can have several node ids. The core needs the one that hubs use for it.
        let used = lock.withLock { inboxHubNodeIDs }
        _ = inboxFleet.setComputers(computers: paired.map { computer in
            let listed = used.contains(computer.nodeID) ? computer.nodeID
                : used.sorted().first { catalog.transportEnvironmentID(forLocalNodeID: $0) == computer.environmentID }
            return FfiInboxComputer(
                environmentId: computer.environmentID,
                nodeId: listed ?? catalog.localNodeID(forTransport: computer.environmentID) ?? computer.nodeID,
                name: computer.name, isConnected: computer.isConnected
            )
        })
        return inboxFleet
    }

    /// One computer's cards, or every open request once.
    func liveInboxItems(environmentID: String? = nil) -> [InboxDecisionItem] {
        if let environmentID { return lock.withLock { inboxByEnv[environmentID] ?? [] } }
        let rows = currentInboxFleet.rows()
        return lock.withLock {
            let cards = inboxByEnv.mapValues { Dictionary($0.map { ($0.id, $0) }) { first, _ in first } }
            // Two hubs can give one item id to two requests of a thread for a moment. The newest one is shown.
            var seen: Set<String> = []
            return rows.compactMap { seen.insert($0.itemId).inserted ? cards[$0.environmentId]?[$0.itemId] : nil }
        }
    }

    /// What an answer to a row needs besides its way there.
    func inboxMeta(of row: FfiInboxRow) -> InboxResolutionMeta? { lock.withLock { inboxMetasByEnv[row.environmentId]?[row.itemId] } }

    /// By item id or request id.
    func inboxResolutionMeta(for id: String) -> InboxResolutionMeta? {
        (try? currentInboxFleet.find(wanted: InboxAnswerRef(itemID: id).wanted)).flatMap(inboxMeta(of:))
    }
}

/// An answer that was not accepted, or could not be sent.
struct InboxAnswerError: LocalizedError, Equatable {
    let message: String
    let failure: FfiInboxAnswerFailure
    var refusal: FfiInboxAnswerRefusal?
    var errorDescription: String? { message }

    init(message: String, failure: FfiInboxAnswerFailure) { (self.message, self.failure) = (message, failure) }

    init(_ refusal: FfiInboxAnswerRefusal) {
        self.refusal = refusal
        failure = refusal == .NotFound ? .closed : .refused
        message = switch refusal {
        case .NotFound: InboxRequestCopy.closed(GoatL10n.activeLocale)
        case .RequestChanged: InboxRequestCopy.changed(GoatL10n.activeLocale)
        default: GoatL10n.sourceText("Open this thread on its host to respond to this request.")
        }
    }

    /// What became of the answer. Without an answer from the computer nobody knows.
    static func failure(of error: any Error) -> FfiInboxAnswerFailure {
        (error as? InboxAnswerError)?.failure ?? inboxAnswerFailure(reason: nil)
    }
}
