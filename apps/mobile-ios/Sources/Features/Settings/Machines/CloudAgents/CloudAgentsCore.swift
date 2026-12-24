import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The cloud agents rules of the shared core (crates/goat2-client-core/src/domains/cloud_agents). Badges, the steps a session offers and
/// the requests all come from there. A build without the library offers no cloud agents, so no rule is written twice.
struct CloudAgentsRules: Sendable {
    var isAvailable: @Sendable (_ hostStatus: String) -> Bool
    var project: @Sendable (_ answer: String, _ overview: String) -> String
    var request: @Sendable (_ step: String) -> String
    /// What a failed step means: refused, repeatable, unknown or lost. The last value is the outcome of an earlier try with the same request id.
    var stepOutcome: @Sendable (_ action: String, _ code: String?, _ held: String?) -> String
    /// Whether a good refresh settles a step, by the time from its last send to the start of the refresh.
    var refreshSettles: @Sendable (_ outcome: String, _ waitedMs: UInt64) -> Bool
    /// The cents of a typed limit. Nil when it is not an amount above the current one.
    var limitCents: @Sendable (_ typed: String, _ current: Int?) -> Int?

    #if canImport(GoatClientCore)
    static let core = CloudAgentsRules(
        isAvailable: { GoatClientCore.cloudAgentsAvailableJson(hostStatusJson: $0) },
        project: { GoatClientCore.projectCloudAgentsJson(resultJson: $0, overviewJson: $1) },
        request: { GoatClientCore.cloudAgentRequestJson(stepJson: $0) },
        stepOutcome: { GoatClientCore.cloudAgentsStepOutcome(action: $0, code: $1, held: $2) },
        refreshSettles: { GoatClientCore.cloudAgentsRefreshSettles(outcome: $0, waitedMs: $1) },
        limitCents: { typed, current in
            GoatClientCore.cloudAgentsCostLimitCents(typed: typed, currentCents: current.map { UInt32(clamping: $0) }).map { Int($0) }
        }
    )
    #else
    static let core = CloudAgentsRules(
        isAvailable: { _ in false }, project: { _, _ in "" }, request: { _ in "" }, stepOutcome: { _, _, _ in "lost" },
        refreshSettles: { _, _ in false }, limitCents: { _, _ in nil }
    )
    #endif

    /// Nil when the core refused the answer.
    func projection(answer: String, overview: String) -> CloudAgentsProjection? {
        Self.data(project(answer, overview)).flatMap { try? JSONDecoder().decode(CloudAgentsProjection.self, from: $0) }
    }

    /// The `request` of a `cloud_agent` command. Nil when the core refused the step.
    func requestJSON(_ step: CloudAgentStep) -> String? {
        Self.data(request(step.json)).flatMap { String(data: $0, encoding: .utf8) }
    }

    private static func data(_ envelope: String) -> Data? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(envelope), root["ok"] as? Bool == true,
              let data = root["data"] as? [String: Any] else { return nil }
        return try? JSONSerialization.data(withJSONObject: data)
    }
}

/// One thing the page does, in the words of the core.
enum CloudAgentStep: Equatable, Sendable {
    case overview
    case list(cursor: String?)
    case open(id: String)
    /// `isAgreed` is set after the person confirmed a step that can start a machine.
    case act(id: String, action: String, isAgreed: Bool, maxCostCents: Int?)

    var json: String {
        var step: [String: Any]
        switch self {
        case .overview: step = ["kind": "overview"]
        case .list(let cursor):
            step = ["kind": "list"]
            if let cursor { step["cursor"] = cursor }
        case .open(let id): step = ["kind": "open", "id": id, "refresh": true]
        case .act(let id, let action, let isAgreed, let maxCostCents):
            step = ["kind": "act", "id": id, "action": action, "allowWake": isAgreed]
            if let maxCostCents { step["maxCostCents"] = maxCostCents }
        }
        return LiveGoatCoreClientProjections.encodeJSON(step)
    }
}

struct CloudAgentsProjection: Decodable, Equatable, Sendable {
    var sessions: [CloudAgentSession]
    var nextCursor: String?
    var needsYou: Int
    var working: Int
}

struct CloudAgentSession: Decodable, Equatable, Identifiable, Sendable {
    struct Badge: Decodable, Equatable, Sendable {
        let key: String
        let tone: String
    }

    struct Action: Decodable, Equatable, Identifiable, Sendable {
        let action: String
        let available: Bool
        let confirm: String?
        var id: String { action }
    }

    let id: String
    let providerId: String
    let accountName: String?
    let title: String?
    let repository: String?
    let branch: String?
    let message: String?
    let badge: Badge
    let notice: String?
    let url: String?
    let pullRequestUrl: String?
    let spentCents: Int?
    let maxCostCents: Int?
    let actions: [Action]
    let updatedAt: String

    var offered: [Action] { actions.filter(\.available) }
}
