import Foundation
import Observation

/// A request only the person can finish. Each kind takes its own answer (host `actor/resolve.rs`), so none of them is an
/// approval: a secret is answered in its thread or declined, a handoff is taken over and handed back, a held message is resent or dropped.
public enum GoatBotPersonRequest: Identifiable, Sendable, Equatable {
    case secret(ThreadSecretRequestCard)
    case handoff(ThreadHumanHandoffCard)
    case resend(ThreadResendRequestCard)
    /// A kind from a newer computer. It is shown with its words and can only be dismissed.
    case unknown(requestID: String, summary: String, canRespond: Bool)

    public var id: String {
        switch self {
        case .secret(let card): card.decisionID
        case .handoff(let card): card.decisionID
        case .resend(let card): card.requestID
        case .unknown(let requestID, _, _): requestID
        }
    }

    /// Kinds that have a card of another type. The last ones are what older pages called an approval.
    private static let drawnElsewhere: Set<String> = [
        "", "approval", "signin", "question", "decision", "usage_limit", "user_input", "user_input_request",
        "command", "file", "file-change", "file_change", "edit", "read", "file-read", "file_read",
        "mcp-elicitation", "mcp_elicitation", "permission", "codex-hooks", "codex_hooks",
    ]

    static func kind(of request: [String: Any]) -> String {
        ((request["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    static func isPersonKind(_ kind: String) -> Bool { !drawnElsewhere.contains(kind) }

    /// The same for a request in the page's checkpoint and one opened after it.
    init?(wire request: [String: Any], canOperate: Bool) {
        let kind = Self.kind(of: request)
        guard Self.isPersonKind(kind),
              let requestID = GoatBotPageProjection.nonEmpty(request["requestId"]) ?? GoatBotPageProjection.nonEmpty(request["id"])
        else { return nil }
        var line = request
        line["canRespond"] = canOperate && ((request["canRespond"] as? Bool) ?? true)
        let summary = GoatBotPageProjection.nonEmpty(request["summary"]) ?? ""
        switch kind {
        case "secret":
            guard let card = LiveGoatCoreClientProjections.parseSecretRequestCard(
                line, typeTag: "request.opened", resolvedRequestID: requestID
            ) else { return nil }
            self = .secret(card)
        case "handoff":
            guard let card = LiveGoatCoreClientProjections.parseHumanHandoffCard(
                line, typeTag: "request.opened", resolvedRequestID: requestID
            ) else { return nil }
            self = .handoff(card)
        case "resend":
            self = .resend(ThreadResendRequestCard(
                requestID: requestID, runID: GoatBotPageProjection.nonEmpty(request["runId"]), summary: summary,
                canRespond: (line["canRespond"] as? Bool) ?? false
            ))
        default:
            self = .unknown(requestID: requestID, summary: summary, canRespond: (line["canRespond"] as? Bool) ?? false)
        }
    }
}

/// The open requests of a page, in the order they were asked.
struct GoatBotPersonRequestFold {
    private var order: [String] = []
    private var byID: [String: GoatBotPersonRequest] = [:]

    var open: [GoatBotPersonRequest] { order.compactMap { byID[$0] } }

    /// True when the request is one of these kinds, so nothing else draws it.
    mutating func record(_ request: [String: Any], canOperate: Bool, resolved: Set<String>) -> Bool {
        guard GoatBotPersonRequest.isPersonKind(GoatBotPersonRequest.kind(of: request)) else { return false }
        guard let parsed = GoatBotPersonRequest(wire: request, canOperate: canOperate), !resolved.contains(parsed.id) else { return true }
        if byID[parsed.id] == nil { order.append(parsed.id) }
        byID[parsed.id] = parsed
        return true
    }

    mutating func close(_ requestID: String) {
        byID[requestID] = nil
        order.removeAll { $0 == requestID }
    }
}

/// What the person did with a request.
public enum GoatBotPersonAnswer: Sendable {
    /// A secret is only declined here. Its value is typed in the thread, where the site and the connection are checked.
    case declineSecret(kind: InboxSecretRequestKind)
    case takeOver(fallbackLocation: String)
    case complete
    case cancel
    case resend
    case drop
}

/// The requests of the open chat and the answers on their way. A handoff's sign-in details stay in memory only.
@Observable
@MainActor
final class GoatBotPersonRequestState {
    fileprivate(set) var open: [GoatBotPersonRequest] = []
    fileprivate(set) var inFlight: Set<String> = []
    fileprivate(set) var errors: [String: String] = [:]
    fileprivate(set) var humans: [String: InboxHandoffHuman] = [:]
    /// Answered here. A page read before the answer arrived must not bring the card back.
    @ObservationIgnored fileprivate var answered: Set<String> = []
    @ObservationIgnored fileprivate var takenOver: Set<String> = []

    func reset() {
        open = []; inFlight = []; errors = [:]; humans = [:]; answered = []; takenOver = []
    }

    func apply(_ incoming: [GoatBotPersonRequest]) {
        let ids = Set(incoming.map(\.id))
        answered.formIntersection(ids)
        takenOver.formIntersection(ids)
        let next = incoming.filter { !answered.contains($0.id) }.map(shown)
        if open != next { open = next }
        let live = Set(next.map(\.id))
        if !inFlight.isSubset(of: live) { inFlight.formIntersection(live) }
        if errors.keys.contains(where: { !live.contains($0) }) { errors = errors.filter { live.contains($0.key) } }
        if humans.keys.contains(where: { !live.contains($0) }) { humans = humans.filter { live.contains($0.key) } }
    }

    fileprivate func close(_ id: String) {
        answered.insert(id)
        open.removeAll { $0.id == id }
        errors[id] = nil
        humans[id] = nil
    }

    fileprivate func opened(_ id: String, human: InboxHandoffHuman?) {
        takenOver.insert(id)
        humans[id] = human
        open = open.map(shown)
    }

    /// The host's request does not say that this phone took the step over.
    private func shown(_ request: GoatBotPersonRequest) -> GoatBotPersonRequest {
        guard case .handoff(let card) = request, card.state == .pending, takenOver.contains(card.decisionID) else { return request }
        return .handoff(card.withState(.opened))
    }
}

extension GoatBotFullViewModel {
    /// Requests only the person can finish, each with a card of its own.
    var personRequests: [GoatBotPersonRequest] { requestState.open }

    @discardableResult
    func answer(_ request: GoatBotPersonRequest, with answer: GoatBotPersonAnswer) async -> Bool {
        let id = request.id, state = requestState
        guard let bot, let chatID, state.open.contains(where: { $0.id == id }), state.inFlight.insert(id).inserted else { return false }
        state.errors[id] = nil
        let captured = generation
        do {
            let human = try await service.answerPersonRequest(
                botID: canonicalServiceBotID(for: bot), chatID: chatID, requestID: id, answer: answer
            )
            guard captured == generation else { return true }
            state.inFlight.remove(id)
            if case .takeOver = answer { state.opened(id, human: human) } else { state.close(id) }
            return true
        } catch {
            guard captured == generation else { return false }
            state.inFlight.remove(id)
            if case GoatBotServiceError.requestNoLongerOpen = error {
                state.close(id)
                return false
            }
            guard !(error is CancellationError) else { return false }
            // An error may repeat what was sent, so a secret's error never shows its own words.
            let message = if case .declineSecret = answer { "" } else { Self.message(for: error) }
            state.errors[id] = message.isEmpty ? BotL10n.requestAnswerFailed(GoatL10n.activeLocale) : message
            return false
        }
    }
}
