#if !canImport(GoatClientCore)
import Foundation

// swift test on a Mac has no Rust core. These are the names and the rules of crates/goat2-client-ffi/src/inbox_requests_ffi.rs, so
// the app calls the core's names everywhere. An app that links the core never compiles this file. The core's own vectors
// (crates/goat2-client-core/tests/fixtures/inbox-requests.json) run through it in Build29InboxCoreTests.

enum FfiInboxRequestKind: Sendable, Equatable, Hashable { case approval, question, decision, resend, signin, secret, handoff, unsupported }
enum FfiInboxReadiness: Sendable, Equatable, Hashable { case ready, needsLoading, ownerOnly, unsupported }
enum FfiInboxAction: Sendable, Equatable, Hashable {
    case accept, acceptForSession, acceptAlways, decline, cancel, answer, decide, resend, drop, takeOver, save, saveLogin, saveCard, reference
}
enum FfiInboxRequestPhase: Sendable, Equatable, Hashable {
    case needsLoading, loading, ready, submitting, resolved, stale, unreachable, ownerOnly, unsupported
}
enum FfiInboxAnswerFailure: Sendable, Equatable, Hashable { case closed, refused, unknown }
enum FfiInboxAnswerRefusal: Error, Equatable, Hashable { case NotFound, Ambiguous, OwnerOnly, NeedsLoading, RequestChanged, Unsupported }
enum FfiInboxListError: Error, Equatable, Hashable { case TooLarge(maxBytes: UInt64), InvalidJson(reason: String) }

struct FfiInboxComputer: Sendable, Equatable, Hashable {
    var environmentId: String
    var nodeId: String?
    var name: String?
    var isConnected: Bool
}

struct FfiInboxMachineRef: Sendable, Equatable, Hashable { var nodeId: String, name: String }

struct FfiInboxRequestFacts: Sendable, Equatable, Hashable {
    var kind: FfiInboxRequestKind, approvalDecisions: [String], hasOptions: Bool, secretKind: String?
}

struct FfiInboxRow: Sendable, Equatable, Hashable {
    var key: String, environmentId: String, itemId: String, ownerId: String, ownerName: String?, threadId: String, requestId: String?
    var title: String, createdAt: String, readiness: FfiInboxReadiness, revision: String, facts: FfiInboxRequestFacts
    var routedToParent: Bool, routeEnvironmentId: String, routeMachine: FfiInboxMachineRef?, isConnected: Bool
}

struct FfiInboxRequestRef: Sendable, Equatable, Hashable {
    var environmentId: String?, threadId: String?, itemId: String?, requestId: String?
}

struct FfiInboxAnswerTarget: Sendable, Equatable, Hashable {
    var environmentId: String, machine: FfiInboxMachineRef?, threadId: String, requestId: String, key: String, isConnected: Bool
}

struct FfiInboxListReport: Sendable, Equatable, Hashable { var changed: Bool, listed: UInt32 }
struct FfiInboxListedRequest: Sendable, Equatable, Hashable {
    var requestId: String?
    var kind: FfiInboxRequestKind
    var words: [String]
}

struct FfiInboxOpenRequest: Sendable, Equatable, Hashable {
    var requestId: String, kind: FfiInboxRequestKind, texts: [String], facts: FfiInboxRequestFacts, readiness: FfiInboxReadiness
    var openedJson: String, itemJson: String?
}

struct FfiInboxActionCommand: Sendable, Equatable, Hashable {
    var command: String, outcome: String?, answerType: String?, keepsOpen: Bool
}

struct FfiInboxRequestState: Sendable, Equatable, Hashable {
    var phase: FfiInboxRequestPhase, requestId: String?, listedRequestId: String?, isListed: Bool, listedReadiness: FfiInboxReadiness
    var listedRevision: String, revision: String, answeredRequestIds: [String], isUnconfirmed: Bool
}

enum FfiInboxRequestEvent: Sendable, Equatable, Hashable {
    case listed(requestId: String?, readiness: FfiInboxReadiness, revision: String)
    case unlisted, load
    case loaded(requestId: String, readiness: FfiInboxReadiness)
    case loadedNothing, loadFailed
    case submit(requestId: String)
    case accepted(keepsOpen: Bool)
    case reopened(requestId: String)
    case failed(failure: FfiInboxAnswerFailure)
}

struct FfiInboxTransition: Sendable, Equatable, Hashable { var state: FfiInboxRequestState, isApplied: Bool }

func inboxIsOwnerOnlyRequest(requestId: String) -> Bool { requestId.hasPrefix("escalation_") }

// MARK: Actions (actions.rs)

func inboxAvailableActions(facts: FfiInboxRequestFacts, phase: FfiInboxRequestPhase, canOperate: Bool) -> [FfiInboxAction] {
    guard phase == .ready, canOperate else { return [] }
    switch facts.kind {
    case .approval:
        if facts.approvalDecisions.isEmpty { return [.accept, .acceptForSession, .decline, .cancel] }
        let known: [String: FfiInboxAction] = [
            "accept": .accept, "acceptForSession": .acceptForSession, "decline": .decline, "cancel": .cancel,
        ]
        return facts.approvalDecisions.reduce(into: []) { if let action = known[$1], !$0.contains(action) { $0.append(action) } }
    case .question: return [.answer, .cancel]
    case .decision: return facts.hasOptions ? [.decide, .answer, .cancel] : [.answer, .cancel]
    case .resend: return [.resend, .drop]
    case .signin: return [.accept, .cancel]
    case .handoff: return [.takeOver, .accept, .cancel]
    case .secret:
        switch facts.secretKind {
        case nil: return [.decline]
        case "login": return [.saveLogin, .decline]
        case "card": return [.saveCard, .decline]
        default: return [.save, .decline]
        }
    case .unsupported: return []
    }
}

func inboxActionCommand(kind: FfiInboxRequestKind, action: FfiInboxAction) -> FfiInboxActionCommand? {
    func resolve(_ outcome: String) -> FfiInboxActionCommand {
        FfiInboxActionCommand(command: "resolve_request", outcome: outcome, answerType: nil, keepsOpen: false)
    }
    func secret(_ type: String) -> FfiInboxActionCommand {
        FfiInboxActionCommand(command: "answer_secret_request", outcome: nil, answerType: type, keepsOpen: false)
    }
    return switch (kind, action) {
    case (.approval, .accept), (.signin, .accept), (.handoff, .accept): resolve("accept")
    case (.approval, .acceptForSession), (.signin, .acceptForSession): resolve("acceptForSession")
    case (.signin, .acceptAlways): resolve("acceptAlways")
    case (.approval, .decline), (.signin, .decline): resolve("decline")
    case (.approval, .cancel), (.signin, .cancel), (.question, .cancel), (.decision, .cancel), (.handoff, .decline), (.handoff, .cancel):
        resolve("cancel")
    case (.question, .answer), (.decision, .answer): resolve("answered")
    case (.decision, .decide): resolve("decided")
    case (.resend, .resend): resolve("resend")
    case (.resend, .drop): resolve("dropped")
    case (.handoff, .takeOver): FfiInboxActionCommand(command: "handoff_take_over", outcome: nil, answerType: nil, keepsOpen: true)
    case (.secret, .save): secret("save")
    case (.secret, .saveLogin): secret("save_login")
    case (.secret, .saveCard): secret("save_card")
    case (.secret, .reference): secret("reference")
    case (.secret, .decline), (.secret, .cancel): secret("decline")
    default: nil
    }
}

// MARK: One request on screen (state.rs)

func inboxAnswerFailure(reason: String?) -> FfiInboxAnswerFailure {
    switch (reason ?? "").trimmingCharacters(in: .whitespacesAndNewlines) {
    case "request_not_found", "thread_not_found": .closed
    case "", "peer_unreachable", "remote_unreachable", "unknown_outcome", "outcome_unknown", "no_answer", "timeout", "timed_out": .unknown
    default: .refused
    }
}

func inboxRequestStateNew() -> FfiInboxRequestState {
    FfiInboxRequestState(
        phase: .needsLoading, requestId: nil, listedRequestId: nil, isListed: false, listedReadiness: .needsLoading, listedRevision: "",
        revision: "", answeredRequestIds: [], isUnconfirmed: false
    )
}

func inboxRequestTransition(state: FfiInboxRequestState, event: FfiInboxRequestEvent) -> FfiInboxTransition {
    var next = state
    return next.apply(event) ? FfiInboxTransition(state: next, isApplied: true) : FfiInboxTransition(state: state, isApplied: false)
}

private extension FfiInboxRequestState {
    /// The list moved on to another request, or dropped the row.
    var isGone: Bool { !isListed || (listedRequestId != nil && listedRequestId != requestId) }

    mutating func moveOn() {
        (revision, phase, requestId, isUnconfirmed) = (listedRevision, .needsLoading, nil, false)
    }

    mutating func list(_ id: String?, _ readiness: FfiInboxReadiness, _ listed: String) {
        let wasListed = isListed
        (isListed, listedRequestId, listedRevision, listedReadiness) = (true, id, listed, readiness)
        if phase == .submitting { return }
        if let id, requestId != id {
            if requestId != nil || phase != .loading { phase = .needsLoading }
            (requestId, isUnconfirmed) = (id, false)
        } else if id != nil {
            if phase == .stale, !wasListed { phase = .needsLoading }
        } else if [.resolved, .stale, .ownerOnly, .unsupported].contains(phase), !wasListed || revision != listed {
            moveOn()
        }
        if id != nil || phase == .needsLoading { revision = listed }
        if let id, answeredRequestIds.contains(id) { phase = .resolved; return }
        switch readiness {
        case .ownerOnly: phase = .ownerOnly
        case .unsupported: phase = .unsupported
        case .ready: if id != nil, phase != .stale { phase = .ready }
        case .needsLoading: break
        }
    }

    mutating func apply(_ event: FfiInboxRequestEvent) -> Bool {
        switch event {
        case .listed(let id, let readiness, let revision):
            list(id.flatMap { $0.isEmpty ? nil : $0 }, readiness, revision)
        case .unlisted:
            (isListed, listedRequestId) = (false, nil)
            if phase != .submitting, phase != .resolved { (phase, isUnconfirmed) = (.stale, false) }
        case .load:
            guard isListed else { return false }
            switch phase {
            case .needsLoading, .unreachable, .stale:
                (phase, revision) = (.loading, listedRevision)
            case .resolved where listedRequestId == nil, .ownerOnly where listedRequestId == nil, .unsupported where listedRequestId == nil:
                moveOn()
                phase = .loading
            default: return false
            }
        case .loaded(let id, let readiness):
            guard !id.isEmpty, readiness != .needsLoading, phase == .loading || phase == .ready, !answeredRequestIds.contains(id),
                  listedRequestId == nil || listedRequestId == id else { return false }
            let isOther = requestId != nil && requestId != id
            if isOther { isUnconfirmed = false }
            if phase == .ready, isOther { phase = .stale; return true }
            requestId = id
            phase = inboxIsOwnerOnlyRequest(requestId: id) || readiness == .ownerOnly ? .ownerOnly
                : readiness == .unsupported ? .unsupported : .ready
        case .loadedNothing:
            guard phase == .loading || phase == .ready else { return false }
            (phase, isUnconfirmed) = (.stale, false)
        case .loadFailed:
            guard phase == .loading else { return false }
            phase = .unreachable
        case .submit(let id):
            guard phase == .ready, requestId == id, !inboxIsOwnerOnlyRequest(requestId: id) else { return false }
            phase = .submitting
        case .accepted(let keepsOpen):
            guard phase == .submitting else { return false }
            isUnconfirmed = false
            if keepsOpen { phase = isGone ? .stale : .ready; return true }
            if let requestId { answeredRequestIds = (answeredRequestIds + [requestId]).suffix(32) }
            phase = .resolved
            if isGone, let next = listedRequestId {
                list(next, listedReadiness, listedRevision)
            } else if isListed, listedRequestId == nil, revision != listedRevision {
                moveOn()
            }
        case .reopened(let id):
            guard answeredRequestIds.contains(id) else { return false }
            answeredRequestIds.removeAll { $0 == id }
            if phase == .resolved, requestId == id { phase = isGone ? .stale : .ready }
        case .failed(let failure):
            guard phase == .submitting else { return false }
            isUnconfirmed = failure == .unknown && !isGone
            phase = isGone || failure == .closed ? .stale : .ready
        }
        return true
    }
}
#endif
