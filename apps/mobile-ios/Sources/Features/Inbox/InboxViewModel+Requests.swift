import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Loading the request behind a listed item, and the answers bound to it. The core keeps the state of each request.
extension InboxViewModel {
    /// What a read depends on. A hub reuses an item id for the next request, so its words and time count too.
    struct RequestKey: Hashable {
        let itemID: String
        let title: String
        let createdAt: Date?
        let requestID: String?
        let needsLoading: Bool
        let reload: Int
    }

    func requestKey(for item: InboxDecisionItem, client: any GoatCoreClientProtocol) -> RequestKey {
        let row = (client as? any InboxRequestLoading)?.inboxRow(for: item)
        return RequestKey(
            itemID: item.id, title: item.title, createdAt: item.createdAt, requestID: row?.requestId,
            needsLoading: row?.readiness == .needsLoading, reload: requestReloads[item.id] ?? 0
        )
    }

    /// The state of an item after its newest row. The stored one changes in [loadRequest] and with an answer.
    private func state(of itemID: String, listedAs row: FfiInboxRow) -> InboxRequestState {
        inboxRequestTransition(
            state: requestStates[itemID] ?? inboxRequestStateNew(),
            event: .listed(requestId: row.requestId, readiness: row.readiness, revision: row.revision)
        ).state
    }

    private func setState(_ state: InboxRequestState, of itemID: String) {
        if requestStates[itemID] != state { requestStates[itemID] = state }
    }

    /// Whether the phone may answer, and whether the request is here yet.
    func access(for item: InboxDecisionItem, client: any GoatCoreClientProtocol) -> InboxRequestAccess {
        _ = accessRevision
        guard let loader = client as? any InboxRequestLoading, let row = loader.inboxRow(for: item) else { return .complete(item) }
        requestRows[item.id] = row
        var access = loader.inboxRequestAccess(for: item)
        let state = state(of: item.id, listedAs: row), loaded = loadedRequests[item.id]
        access.requestID = loaded?.requestID ?? (row.readiness == .ready ? state.requestId : nil)
        access.state = switch state.phase {
        // The card stays while its answer is on its way.
        case .submitting: .ready
        // An answer was taken back, and its content has to be read again.
        case .ready where loaded == nil && row.readiness != .ready: unreadableRequests.contains(item.id) ? .unreachable : .loading
        default: state.phase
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

    // MARK: Answers

    /// Submits the request on screen, and gives the id its answer goes out under. nil when nothing may be sent: the card showed
    /// another request than the one held now, or an answer is on its way already.
    func beginAnswer(for item: InboxDecisionItem, shown: String?, client: (any GoatCoreClientProtocol)? = nil) -> String? {
        if let row = (client as? any InboxRequestLoading)?.inboxRow(for: item) { requestRows[item.id] = row }
        // A client without lists has nothing to follow.
        guard let row = requestRows[item.id] else { return item.id }
        let state = state(of: item.id, listedAs: row), loaded = loadedRequests[item.id]?.requestID
        guard state.phase != .submitting, state.phase != .resolved else { return nil }
        // A tap can arrive after the next request of the thread was read, and that one was never on screen.
        let submitted = (loaded ?? state.requestId).flatMap { held in
            shown == held || (shown == nil && loaded == nil) ? inboxRequestTransition(state: state, event: .submit(requestId: held)) : nil
        }
        guard let submitted, submitted.isApplied else {
            reportItemError(InboxRequestCopy.changed(GoatL10n.activeLocale), for: item.id)
            return nil
        }
        setState(submitted.state, of: item.id)
        return InboxAnswerRef(item, requestID: submitted.state.requestId, loadedRequestID: loaded).decisionID
    }

    /// The computer took the answer. The list still names the request until the computer sends the next one.
    func noteAnswered(_ item: InboxDecisionItem, keepsOpen: Bool) {
        guard let state = requestStates[item.id] else { return }
        let accepted = inboxRequestTransition(state: state, event: .accepted(keepsOpen: keepsOpen))
        guard accepted.isApplied else { return }
        setState(accepted.state, of: item.id)
        guard !keepsOpen else { return }
        if refusals == nil { refusals = InboxRefusalObserver { [weak self] in self?.noteRefusedAnswers($0) } }
        if let loaded = loadedRequests.removeValue(forKey: item.id) { dropDrafts(item, questions: loaded.questions) }
        requestReloads[item.id, default: 0] &+= 1
    }

    /// The computer refused, or the answer got lost. The thread says whether the request is still open.
    func noteAnswerFailed(itemID: String, _ error: any Error) { failAnswer(itemID: itemID, InboxAnswerError.failure(of: error)) }

    /// The person took the answer back before it was sent.
    func reopenRequest(itemID: String) { failAnswer(itemID: itemID, .refused) }

    private func failAnswer(itemID: String, _ failure: FfiInboxAnswerFailure) {
        guard let state = requestStates[itemID] else { return }
        let failed = inboxRequestTransition(state: state, event: .failed(failure: failure))
        guard failed.isApplied else { return }
        setState(failed.state, of: itemID)
        requestReloads[itemID, default: 0] &+= 1
    }

    /// The outbox took an answer, and the computer refused it later. The request is still open, so it can be answered again.
    func noteRefusedAnswers(_ refused: [RefusedOfflineApproval]) {
        for request in Set(refused.compactMap { InboxOutboxEntryID.requestID(in: $0.id) }) {
            for (itemID, state) in requestStates {
                let reopened = inboxRequestTransition(state: state, event: .reopened(requestId: request))
                guard reopened.isApplied else { continue }
                setState(reopened.state, of: itemID)
                requestReloads[itemID, default: 0] &+= 1
            }
        }
    }

    // MARK: Loading

    /// Reads the request from its thread. Runs when a card opens, when its request changes, and on Retry. What is on screen
    /// stays there while it is read again.
    func loadRequest(_ item: InboxDecisionItem, client: any GoatCoreClientProtocol) async {
        guard let loader = client as? any InboxRequestLoading, let row = loader.inboxRow(for: item) else {
            forgetRequest(item.id)
            return
        }
        requestRows[item.id] = row
        let listed = state(of: item.id, listedAs: row), before = requestStates[item.id]
        if before?.phase != .submitting, let previous = before?.requestId, previous != listed.requestId {
            // The list names another request now.
            dropDrafts(item, questions: loadedRequests.removeValue(forKey: item.id)?.questions ?? item.questions)
        }
        setState(listed, of: item.id)
        let token = UUID()
        requestLoadTokens[item.id] = token
        guard row.readiness == .needsLoading || listed.phase == .stale || listed.phase == .unreachable else {
            if listed.phase == .ready { loadedRequests[item.id] = nil }
            return
        }
        if [.needsLoading, .unreachable, .stale].contains(listed.phase) { apply(.load, to: item.id) }
        if unreadableRequests.contains(item.id) { unreadableRequests.remove(item.id) }
        let route = Self.threadRoute(of: item)
        do {
            let request = try await loader.loadInboxRequest(
                for: item, threadID: route.threadID, machineID: route.machineID, keeping: loadedRequests[item.id]?.requestID,
                answered: listed.answeredRequestIds
            )
            guard requestLoadTokens[item.id] == token else { return }
            show(request, for: item)
        } catch {
            guard requestLoadTokens[item.id] == token else { return }
            if error is CancellationError || Task.isCancelled {
                if requestStates[item.id]?.phase == .loading { setState(listed, of: item.id) }
            } else if error as? InboxRequestLoadError == .closed {
                closeRequest(item)
            } else if row.readiness == .ready {
                // The computer called it closed, and its thread cannot say otherwise now.
                setState(listed, of: item.id)
            } else {
                apply(.loadFailed, to: item.id)
                unreadableRequests.insert(item.id)
            }
        }
    }

    @discardableResult
    private func apply(_ event: FfiInboxRequestEvent, to itemID: String) -> Bool {
        let next = inboxRequestTransition(state: requestStates[itemID] ?? inboxRequestStateNew(), event: event)
        setState(next.state, of: itemID)
        return next.isApplied
    }

    private func show(_ request: InboxLoadedRequest, for item: InboxDecisionItem) {
        // The answer on its way belongs to the request it names.
        guard requestStates[item.id]?.phase != .submitting else { return }
        let loaded = FfiInboxRequestEvent.loaded(requestId: request.requestID, readiness: request.readiness)
        // The request on screen is over, and the thread has the next one.
        if !apply(loaded, to: item.id) || requestStates[item.id]?.phase == .stale, apply(.load, to: item.id) { apply(loaded, to: item.id) }
        guard let state = requestStates[item.id], state.phase != .resolved else { return }
        guard state.requestId == request.requestID, state.phase != .loading, state.phase != .stale else { return closeRequest(item) }
        if let shown = loadedRequests[item.id], shown.requestID != request.requestID { dropDrafts(item, questions: shown.questions) }
        loadedRequests[item.id] = request
    }

    /// The thread has no such open request.
    private func closeRequest(_ item: InboxDecisionItem) {
        guard let phase = requestStates[item.id]?.phase, phase != .submitting, phase != .resolved else { return }
        if let shown = loadedRequests.removeValue(forKey: item.id) { dropDrafts(item, questions: shown.questions) }
        if !apply(.loadedNothing, to: item.id), apply(.load, to: item.id) { apply(.loadedNothing, to: item.id) }
    }

    private func forgetRequest(_ itemID: String) {
        requestLoadTokens[itemID] = nil
        // A staged answer still goes out.
        guard requestStates[itemID]?.phase != .submitting else { return }
        requestRows[itemID] = nil
        if loadedRequests[itemID] != nil { loadedRequests[itemID] = nil }
        if requestStates[itemID] != nil { requestStates[itemID] = nil }
    }

    /// A choice made for one request never moves to the next one.
    private func dropDrafts(_ item: InboxDecisionItem, questions: [InboxQuestion]) {
        decisionOptionIDs[item.id] = nil
        for question in questions {
            let key = Self.draftKey(itemID: item.id, questionID: question.id)
            questionSelections[key] = nil
            customAnswers[key] = nil
        }
        clearSecretDrafts(itemID: item.id)
        dropHandoff(itemID: item.id)
    }
}

/// The outbox entry of an answer given while its computer was away.
enum InboxOutboxEntryID {
    private static let kinds = ["approval-", "dismiss-", "answer-"]

    static func approval(_ requestID: String, key: String) -> String { kinds[0] + requestID + "-" + key }
    static func dismissal(_ requestID: String, key: String) -> String { kinds[1] + requestID + "-" + key }
    static func answer(_ requestID: String, key: String) -> String { kinds[2] + requestID + "-" + key }

    /// The key is a UUID, so its length says where the request id ends.
    static func requestID(in entryID: String) -> String? {
        guard let kind = kinds.first(where: entryID.hasPrefix) else { return nil }
        let rest = entryID.dropFirst(kind.count)
        guard rest.count > 37 else { return nil }
        return String(rest.dropLast(37))
    }
}

/// Hears about answers a computer refused after the outbox had taken them.
///
/// The deinit is a plain one: a screen releases its model outside a task, and an isolated deinit aborts there on iOS 26.0.
final class InboxRefusalObserver: @unchecked Sendable {
    private let token: any NSObjectProtocol

    init(_ onRefusal: @escaping @MainActor ([RefusedOfflineApproval]) -> Void) {
        token = NotificationCenter.default.addObserver(forName: .goatOfflineApprovalRefused, object: nil, queue: .main) { note in
            let refused = ((note.object as? RefusedOfflineApprovalStore) ?? .shared).pending
            MainActor.assumeIsolated { onRefusal(refused) }
        }
    }

    deinit { NotificationCenter.default.removeObserver(token) }
}
