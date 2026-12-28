import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The rules of a cloud start in the shared core (crates/goat2-client-core/src/domains/cloud_agents/choice.rs and start.rs): the models and
/// efforts of an account, what became of a choice, and the requests. Nothing of it is written again here.
struct CloudStartRules: Sendable {
    var form: @Sendable (_ overview: String, _ input: String) -> String
    var request: @Sendable (_ overview: String, _ step: String) -> String
    var check: @Sendable (_ answer: String) -> String
    /// new, repeat or ask, by the outcome of an earlier start.
    var retry: @Sendable (_ held: String?, _ isSame: Bool) -> String

    #if canImport(GoatClientCore)
    static let core = CloudStartRules(
        form: { GoatClientCore.cloudStartFormJson(overviewJson: $0, inputJson: $1) },
        request: { GoatClientCore.cloudStartRequestJson(overviewJson: $0, stepJson: $1) },
        check: { GoatClientCore.projectCloudPreflightJson(resultJson: $0) },
        retry: { GoatClientCore.cloudAgentsStartRetry(held: $0, isSame: $1) }
    )
    #else
    static let core = CloudStartRules(form: { _, _ in "" }, request: { _, _ in "" }, check: { _ in "" }, retry: { _, _ in "ask" })
    #endif

    /// The choices after a change, as the accounts are in `overview`. Nil when the core refused the input.
    func form(overview: String, choice: CloudStartChoice, change: CloudStartChange? = nil) -> CloudStartForm? {
        var input: [String: Any] = ["choice": choice.object]
        if let change { input["change"] = change.object }
        return Self.data(form(overview, LiveGoatCoreClientProjections.encodeJSON(input))).flatMap(Self.decode)
    }

    /// The request of a step, or the code of why nothing may be sent.
    func request(overview: String, step: CloudStartStep) -> Result<String, CloudStartRefusal> {
        let answer = request(overview, LiveGoatCoreClientProjections.encodeJSON(step.object))
        if let data = Self.data(answer) { return .success(LiveGoatCoreClientProjections.encodeJSON(data)) }
        let error = LiveGoatCoreClientProjections.parseJSONObject(answer)?["error"] as? [String: Any]
        return .failure(CloudStartRefusal(code: error?["code"] as? String ?? "invalid_request"))
    }

    func check(answer: String) -> CloudRepositoryCheck? { Self.data(check(answer)).flatMap(Self.decode) }

    private static func data(_ envelope: String) -> [String: Any]? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(envelope), root["ok"] as? Bool == true else { return nil }
        return root["data"] as? [String: Any]
    }

    private static func decode<T: Decodable>(_ data: [String: Any]) -> T? {
        try? JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: data))
    }
}

struct CloudStartRefusal: Error, Equatable, Sendable {
    let code: String
}

/// What the person chose. It goes back to the core as it came.
struct CloudStartChoice: Codable, Equatable, Sendable {
    struct Account: Codable, Hashable, Sendable {
        let providerId: String
        let providerInstanceId: String
    }

    struct Model: Codable, Hashable, Identifiable, Sendable {
        let id: String
        let label: String
    }

    var account: Account?
    /// Nil is the provider's default.
    var model: Model?
    /// Nil is the model's default.
    var effort: String?

    fileprivate var object: [String: Any] {
        let data = try? JSONEncoder().encode(self)
        return data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
    }
}

enum CloudStartChange: Equatable, Sendable {
    case account(CloudStartChoice.Account)
    case model(String?)
    case effort(String?)

    fileprivate var object: [String: Any] {
        switch self {
        case .account(let account):
            ["kind": "account", "providerId": account.providerId, "providerInstanceId": account.providerInstanceId]
        case .model(let id): id.map { ["kind": "model", "id": $0] } ?? ["kind": "model"]
        case .effort(let value): value.map { ["kind": "effort", "value": $0] } ?? ["kind": "effort"]
        }
    }
}

struct CloudStartForm: Decodable, Equatable, Sendable {
    struct Account: Decodable, Equatable, Identifiable, Sendable {
        let providerId: String
        let providerInstanceId: String
        let provider: String
        let driver: String
        let name: String
        let standing: String
        let available: Bool
        var ref: CloudStartChoice.Account { .init(providerId: providerId, providerInstanceId: providerInstanceId) }
        var id: CloudStartChoice.Account { ref }
    }

    struct Effort: Decodable, Equatable, Identifiable, Sendable {
        let value: String
        let label: String
        var id: String { value }
    }

    let choice: CloudStartChoice
    let accounts: [Account]
    let account: Account?
    let models: [CloudStartChoice.Model]
    let efforts: [Effort]
    /// choose, needs_model or none.
    let effortState: String
    /// Why nothing can start with this choice. Nil when it can.
    let problem: String?
    /// The name of the model or effort that is gone.
    let unavailable: String?
}

/// The repository a session works in. Without a branch it is the default one.
struct CloudStartPlace: Equatable, Sendable {
    let repository: String
    var branch: String?

    fileprivate var object: [String: Any] {
        var place: [String: Any] = ["repository": repository]
        if let branch { place["branch"] = branch }
        return place
    }
}

/// A project of the machine that has a repository.
struct CloudStartProject: Equatable, Identifiable, Sendable {
    let id: String
    let title: String
    let repository: String
}

struct CloudRepositoryCheck: Decodable, Equatable, Sendable {
    struct Repository: Decodable, Equatable, Sendable {
        let state: String
        let access: String
        let actionUrl: String?
    }

    /// ready, blocked or unverified.
    let state: String
    let repos: [Repository]

    /// The repository that decides.
    var deciding: Repository? { repos.first { $0.state == state } ?? repos.first }
}

/// What a check said, with what was asked. The core counts it for no other account, repository or branch.
struct CloudStartChecked: Equatable, Sendable {
    let account: CloudStartChoice.Account
    let place: CloudStartPlace
    let state: String

    fileprivate var object: [String: Any] {
        ["account": ["providerId": account.providerId, "providerInstanceId": account.providerInstanceId], "place": place.object, "state": state]
    }
}

enum CloudStartStep {
    case check(CloudStartChoice, CloudStartPlace, refresh: Bool)
    case start(CloudStartChoice, message: String, CloudStartPlace?, check: CloudStartChecked?, isAgreed: Bool)

    fileprivate var object: [String: Any] {
        switch self {
        case .check(let choice, let place, let refresh):
            return ["kind": "check", "choice": choice.object, "place": place.object, "refresh": refresh]
        case .start(let choice, let message, let place, let check, let isAgreed):
            var step: [String: Any] = ["kind": "start", "choice": choice.object, "message": message, "isAgreed": isAgreed]
            if let place { step["place"] = place.object }
            if let check { step["check"] = check.object }
            return step
        }
    }
}
