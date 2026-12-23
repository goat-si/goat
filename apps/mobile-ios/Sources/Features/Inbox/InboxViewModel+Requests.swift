import Foundation

/// Loading the request behind a listed item, and the answers bound to it.
extension InboxViewModel {
    /// What a read depends on. A hub reuses an item id for the next request, so its words and time count too.
    struct RequestKey: Hashable {
        let itemID: String
        let title: String
        let createdAt: Date?
        let needsLoading: Bool
        let reload: Int
    }

    func requestKey(for item: InboxDecisionItem, client: any GoatCoreClientProtocol) -> RequestKey {
        RequestKey(
            itemID: item.id, title: item.title, createdAt: item.createdAt,
            needsLoading: listedAccess(item, client).state == .needsLoading, reload: requestReloads[item.id] ?? 0
        )
    }

    private func listedAccess(_ item: InboxDecisionItem, _ client: any GoatCoreClientProtocol) -> InboxRequestAccess {
        (client as? any InboxRequestLoading)?.inboxRequestAccess(for: item) ?? .complete(item)
    }

    /// Whether the phone may answer, and whether the request is here yet.
    func access(for item: InboxDecisionItem, client: any GoatCoreClientProtocol) -> InboxRequestAccess {
        _ = accessRevision
        var access = listedAccess(item, client)
        guard access.state == .needsLoading else { return access }
        if let loaded = loadedRequests[item.id] {
            access.state = loaded.isOwnerOnly ? .ownerOnly : .ready
        } else if let progress = requestProgress[item.id] {
            access.state = progress
        }
        return access
    }

    /// The item as its card shows it: with the thread's content once that is loaded, and answerable only while the phone may
    /// answer it.
    func presented(_ item: InboxDecisionItem, client: any GoatCoreClientProtocol) -> InboxDecisionItem {
        let access = access(for: item, client: client)
        let filled = loadedRequests[item.id]?.filling(item) ?? item
        return filled.answerable(filled.canOperate && access.canOperate && access.state == .ready)
    }

    /// The live client is not observable. The card calls this when the workspace changed.
    func refreshAccess() { accessRevision &+= 1 }

    func canDismiss(_ item: InboxDecisionItem, client: any GoatCoreClientProtocol) -> Bool {
        if let loaded = loadedRequests[item.id] { return loaded.canDismiss }
        return (client as? any InboxFirstAnswerReading)?.canDismissQuestion(itemID: item.id) == true
    }

    /// The id an answer goes out under.
    func answerID(for item: InboxDecisionItem) -> String {
        loadedRequests[item.id].map { InboxAnswerID.make(itemID: item.id, requestID: $0.requestID) } ?? item.id
    }

    /// Reads the request from its thread. Runs when a card opens, when its request changes, and on Retry. What is on screen
    /// stays there while it is read again.
    func loadRequest(_ item: InboxDecisionItem, client: any GoatCoreClientProtocol) async {
        guard let loader = client as? any InboxRequestLoading, loader.inboxRequestAccess(for: item).state == .needsLoading else {
            forgetRequest(item.id)
            return
        }
        let token = UUID()
        requestLoadTokens[item.id] = token
        if loadedRequests[item.id] == nil, requestProgress[item.id] != .answered { requestProgress[item.id] = .loading }
        guard case .resolved(let threadID, let machineID) = resolveThreadOpen(for: item, in: nil) else {
            if requestProgress[item.id] == .loading { requestProgress[item.id] = .failed(.closed) }
            return
        }
        do {
            let request = try await loader.loadInboxRequest(
                for: item, threadID: threadID, machineID: machineID, keeping: loadedRequests[item.id]?.requestID,
                answered: answeredRequestIDs[item.id] ?? []
            )
            guard requestLoadTokens[item.id] == token else { return }
            if let shown = loadedRequests[item.id], shown.requestID != request.requestID { dropDrafts(item, of: shown) }
            requestProgress[item.id] = nil
            loadedRequests[item.id] = request
        } catch {
            guard requestLoadTokens[item.id] == token else { return }
            if error is CancellationError || Task.isCancelled {
                if requestProgress[item.id] == .loading { requestProgress[item.id] = nil }
            } else if error as? InboxRequestLoadError == .closed {
                if let shown = loadedRequests.removeValue(forKey: item.id) { dropDrafts(item, of: shown) }
                if requestProgress[item.id] != .answered { requestProgress[item.id] = .failed(.closed) }
            } else if loadedRequests[item.id] == nil, requestProgress[item.id] != .answered {
                requestProgress[item.id] = .failed(.unreachable)
            }
        }
    }

    /// The answer sent under `answerID` arrived. The list still names the request until the computer sends the next one.
    func noteAnswered(_ item: InboxDecisionItem, answerID: String) {
        guard let requestID = InboxAnswerID.parse(answerID).requestID else { return }
        answeredRequestIDs[item.id, default: []].insert(requestID)
        // Another request can be on screen by the time a staged answer goes out.
        guard let loaded = loadedRequests[item.id], loaded.requestID == requestID else { return }
        loadedRequests[item.id] = nil
        dropDrafts(item, of: loaded)
        requestProgress[item.id] = .answered
        requestReloads[item.id, default: 0] &+= 1
    }

    /// The computer refused, or the answer got lost. The thread says whether the request is still open.
    func noteAnswerFailed(itemID: String) {
        guard loadedRequests[itemID] != nil else { return }
        requestReloads[itemID, default: 0] &+= 1
    }

    private func forgetRequest(_ itemID: String) {
        requestLoadTokens[itemID] = nil
        if loadedRequests[itemID] != nil { loadedRequests[itemID] = nil }
        if requestProgress[itemID] != nil { requestProgress[itemID] = nil }
    }

    /// A choice made for one request never moves to the next one.
    private func dropDrafts(_ item: InboxDecisionItem, of request: InboxLoadedRequest) {
        decisionOptionIDs[item.id] = nil
        for question in request.questions {
            let key = Self.draftKey(itemID: item.id, questionID: question.id)
            questionSelections[key] = nil
            customAnswers[key] = nil
        }
        clearSecretDrafts(itemID: item.id)
        dropHandoff(itemID: item.id)
    }
}
