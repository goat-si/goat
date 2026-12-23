import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// How far one request on screen is, from its summary to its answer. The core decides every step.
typealias InboxRequestState = FfiInboxRequestState
typealias InboxRequestPhase = FfiInboxRequestPhase

struct InboxRequestAccess: Sendable, Equatable {
    /// The phone's own permission on the computer that carries the request.
    var canOperate: Bool
    /// The computer said that this phone may not operate. An unknown permission is not a missing one.
    var isPermissionMissing: Bool
    var state: InboxRequestPhase
    /// The computer that asks.
    var machineName: String?
    /// The request on screen. Every answer names it.
    var requestID: String?

    /// A client that does not load requests lists them complete.
    static func complete(_ item: InboxDecisionItem) -> InboxRequestAccess {
        InboxRequestAccess(canOperate: item.canOperate, isPermissionMissing: !item.canOperate, state: .ready, machineName: nil)
    }
}

/// The open request behind a listed item, read from its thread.
struct InboxLoadedRequest: Sendable, Equatable {
    let requestID: String
    var readiness: FfiInboxReadiness = .ready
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

enum InboxRequestLoadError: Error, Equatable {
    case closed
}

/// Reads what an Inbox list leaves out of a request.
protocol InboxRequestLoading: Sendable {
    /// The core's row of a listed item, or nil when no list has it.
    func inboxRow(for item: InboxDecisionItem) -> FfiInboxRow?
    func inboxRequestAccess(for item: InboxDecisionItem) -> InboxRequestAccess
    /// `keeping` is the request on screen: it stays while it is open. `answered` are requests this phone already answered.
    /// Throws `InboxRequestLoadError.closed` when the thread has no such open request.
    func loadInboxRequest(
        for item: InboxDecisionItem, threadID: String, machineID: String?, keeping: String?, answered: [String]
    ) async throws -> InboxLoadedRequest
}

extension CutoverGatedGoatCoreClient: InboxRequestLoading {
    private var requestLoader: (any InboxRequestLoading)? { readyForwardingTarget as? any InboxRequestLoading }

    func inboxRow(for item: InboxDecisionItem) -> FfiInboxRow? { requestLoader?.inboxRow(for: item) }

    func inboxRequestAccess(for item: InboxDecisionItem) -> InboxRequestAccess {
        requestLoader?.inboxRequestAccess(for: item) ?? .complete(item)
    }

    func loadInboxRequest(
        for item: InboxDecisionItem, threadID: String, machineID: String?, keeping: String?, answered: [String]
    ) async throws -> InboxLoadedRequest {
        guard let requestLoader else { throw GoatCoreError.coreBindingNotAttached(operation: "loadInboxRequest") }
        return try await requestLoader.loadInboxRequest(for: item, threadID: threadID, machineID: machineID, keeping: keeping, answered: answered)
    }
}

extension DeferredLiveGoatCoreClient: InboxRequestLoading {
    private var requestLoader: (any InboxRequestLoading)? { resolvedClientIfReady() as? any InboxRequestLoading }

    func inboxRow(for item: InboxDecisionItem) -> FfiInboxRow? { requestLoader?.inboxRow(for: item) }

    func inboxRequestAccess(for item: InboxDecisionItem) -> InboxRequestAccess {
        requestLoader?.inboxRequestAccess(for: item) ?? .complete(item)
    }

    func loadInboxRequest(
        for item: InboxDecisionItem, threadID: String, machineID: String?, keeping: String?, answered: [String]
    ) async throws -> InboxLoadedRequest {
        guard let requestLoader else { throw GoatCoreError.coreBindingNotAttached(operation: "loadInboxRequest") }
        return try await requestLoader.loadInboxRequest(for: item, threadID: threadID, machineID: machineID, keeping: keeping, answered: answered)
    }
}
