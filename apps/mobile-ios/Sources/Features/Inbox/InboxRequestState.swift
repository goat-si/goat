import Foundation

/// How far a listed request is from being answered on this phone. Whether the phone may answer at all is
/// `InboxRequestAccess.canOperate`.
enum InboxRequestState: Sendable, Equatable {
    case ready
    /// The list carries a summary or a shortened copy. The request itself is in its thread.
    case needsLoading
    case loading
    case failed(InboxRequestFailure)
    /// The computer takes this answer only from its own GOAT window.
    case ownerOnly
    /// This phone answered it, and the list has not caught up.
    case answered
}

enum InboxRequestFailure: Sendable, Equatable {
    /// The thread was read and has no such open request.
    case closed
    case unreachable
}

struct InboxRequestAccess: Sendable, Equatable {
    /// The phone's own permission on the computer that carries the request.
    var canOperate: Bool
    /// The computer said that this phone may not operate. An unknown permission is not a missing one.
    var isPermissionMissing: Bool
    var state: InboxRequestState
    /// The computer that asks.
    var machineName: String?
    /// The request on screen, when it was read from its thread. Every answer names it.
    var requestID: String?

    /// A client that does not load requests lists them complete.
    static func complete(_ item: InboxDecisionItem) -> InboxRequestAccess {
        InboxRequestAccess(canOperate: item.canOperate, isPermissionMissing: !item.canOperate, state: .ready, machineName: nil)
    }
}

/// The open request behind a listed item, read from its thread.
struct InboxLoadedRequest: Sendable, Equatable {
    let requestID: String
    var isOwnerOnly = false
    /// The question may be closed without an answer.
    var canDismiss = false
    var approval: InboxApprovalRequest?
    var questions: [InboxQuestion] = []
    var decision: InboxDurableDecision?
    var handoff: InboxHandoffRequest?
    var secret: InboxSecretRequest?

    /// The listed item with the content of its thread. It keeps its place in the list.
    func filling(_ item: InboxDecisionItem) -> InboxDecisionItem {
        item.replacing(approval: approval, questions: questions, decision: decision, handoff: handoff, secret: secret, canOperate: true)
    }
}

extension InboxDecisionItem {
    func replacing(
        approval: InboxApprovalRequest?, questions: [InboxQuestion], decision: InboxDurableDecision?,
        handoff: InboxHandoffRequest?, secret: InboxSecretRequest?, canOperate: Bool
    ) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id, threadID: threadID, kind: kind, title: title, summary: summary, requiresBiometricApproval: requiresBiometricApproval,
            machineID: machineID, threadTitle: threadTitle, routedToParent: routedToParent, parentTitle: parentTitle,
            escalation: escalation, approval: approval, questions: questions, decision: decision, handoff: handoff, secret: secret,
            canOperate: canOperate, isPaused: isPaused, createdAt: createdAt
        )
    }

    func answerable(_ canOperate: Bool) -> InboxDecisionItem {
        guard canOperate != self.canOperate else { return self }
        return replacing(approval: approval, questions: questions, decision: decision, handoff: handoff, secret: secret, canOperate: canOperate)
    }
}

/// The id an answer is sent under. A hub gives the next request of a thread the same item id, so an answer to a loaded
/// request also names the request that was on screen.
enum InboxAnswerID {
    private static let separator: Character = "\u{1F}"

    static func make(itemID: String, requestID: String) -> String { itemID + String(separator) + requestID }

    static func parse(_ id: String) -> (itemID: String, requestID: String?) {
        guard let cut = id.lastIndex(of: separator) else { return (id, nil) }
        return (String(id[..<cut]), String(id[id.index(after: cut)...]))
    }
}

enum InboxRequestLoadError: Error, Equatable {
    case closed
}

/// Reads what an Inbox list leaves out of a request.
protocol InboxRequestLoading: Sendable {
    func inboxRequestAccess(for item: InboxDecisionItem) -> InboxRequestAccess
    /// `keeping` is the request on screen: it stays while it is open. `answered` are requests this phone already answered.
    /// Throws `InboxRequestLoadError.closed` when the thread has no such open request.
    func loadInboxRequest(
        for item: InboxDecisionItem, threadID: String, machineID: String?, keeping: String?, answered: Set<String>
    ) async throws -> InboxLoadedRequest
}

extension CutoverGatedGoatCoreClient: InboxRequestLoading {
    private var requestLoader: (any InboxRequestLoading)? { readyForwardingTarget as? any InboxRequestLoading }

    func inboxRequestAccess(for item: InboxDecisionItem) -> InboxRequestAccess {
        requestLoader?.inboxRequestAccess(for: item) ?? .complete(item)
    }

    func loadInboxRequest(
        for item: InboxDecisionItem, threadID: String, machineID: String?, keeping: String?, answered: Set<String>
    ) async throws -> InboxLoadedRequest {
        guard let requestLoader else { throw GoatCoreError.coreBindingNotAttached(operation: "loadInboxRequest") }
        return try await requestLoader.loadInboxRequest(for: item, threadID: threadID, machineID: machineID, keeping: keeping, answered: answered)
    }
}

extension DeferredLiveGoatCoreClient: InboxRequestLoading {
    private var requestLoader: (any InboxRequestLoading)? { resolvedClientIfReady() as? any InboxRequestLoading }

    func inboxRequestAccess(for item: InboxDecisionItem) -> InboxRequestAccess {
        requestLoader?.inboxRequestAccess(for: item) ?? .complete(item)
    }

    func loadInboxRequest(
        for item: InboxDecisionItem, threadID: String, machineID: String?, keeping: String?, answered: Set<String>
    ) async throws -> InboxLoadedRequest {
        guard let requestLoader else { throw GoatCoreError.coreBindingNotAttached(operation: "loadInboxRequest") }
        return try await requestLoader.loadInboxRequest(for: item, threadID: threadID, machineID: machineID, keeping: keeping, answered: answered)
    }
}
