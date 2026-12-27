import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// What this phone may do on the computer, as its pairing says.
struct ProjectServersAccess: Equatable, Sendable {
    var canOperate = false
    var canWriteSettings = false
}

/// The project server rules of the shared core (crates/goat2-client-core/src/domains/project_servers). What a server looks like, what a
/// person can do with it, the commands and what a refusal means all come from there. A build without the library shows no servers, so no
/// rule is written twice.
struct ProjectServersRules: Sendable {
    var isAvailable: @Sendable (_ hostStatus: String) -> Bool
    var request: @Sendable (_ step: String) -> String
    var project: @Sendable (_ reply: String, _ access: ProjectServersAccess) -> String
    var logs: @Sendable (_ reply: String) -> String
    /// What a failed step means: not_allowed, gone, refused or unsure.
    var failure: @Sendable (_ code: String?) -> String

    #if canImport(GoatClientCore)
    static let core = ProjectServersRules(
        isAvailable: { GoatClientCore.projectServersAvailableJson(hostStatusJson: $0) },
        request: { GoatClientCore.projectServerRequestJson(stepJson: $0) },
        project: {
            GoatClientCore.projectServersJson(replyJson: $0, canOperate: $1.canOperate, canWriteSettings: $1.canWriteSettings)
        },
        logs: { GoatClientCore.projectServerLogsJson(replyJson: $0) },
        failure: { GoatClientCore.projectServerFailureKind(code: $0) }
    )
    #else
    static let core = ProjectServersRules(
        isAvailable: { _ in false }, request: { _ in "" }, project: { _, _ in "" }, logs: { _ in "" }, failure: { _ in "unsure" }
    )
    #endif

    /// Nil when the core refused the step.
    func command(_ step: ProjectServerStep) -> ProjectServerCommand? {
        guard let data = Self.data(request(step.json)), let method = data["method"] as? String,
              let params = data["params"] as? [String: Any] else { return nil }
        return ProjectServerCommand(method: method, paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params))
    }

    /// Nil when the core refused the answer.
    func page(reply: String, access: ProjectServersAccess) -> ProjectServersPage? { Self.decode(project(reply, access)) }

    func output(reply: String) -> ProjectServerOutput? { Self.decode(logs(reply)) }

    private static func data(_ envelope: String) -> [String: Any]? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(envelope), root["ok"] as? Bool == true else { return nil }
        return root["data"] as? [String: Any]
    }

    private static func decode<T: Decodable>(_ envelope: String) -> T? {
        guard let object = data(envelope), let json = try? JSONSerialization.data(withJSONObject: object) else { return nil }
        return try? JSONDecoder().decode(T.self, from: json)
    }
}

struct ProjectServerCommand: Equatable, Sendable {
    let method: String
    let paramsJSON: String
}

/// One thing the page does, in the words of the core.
enum ProjectServerStep: Equatable, Sendable {
    case list(projectID: String)
    case logs(serverID: String)
    case act(serverID: String, action: String)
    case keep(serverID: String, keepRunning: Bool)
    case stopAll(projectID: String)

    var json: String {
        let step: [String: Any] = switch self {
        case .list(let projectID): ["kind": "list", "projectId": projectID]
        case .logs(let serverID): ["kind": "logs", "serverId": serverID]
        case .act(let serverID, let action): ["kind": "act", "serverId": serverID, "action": action]
        case .keep(let serverID, let keepRunning): ["kind": "keep", "serverId": serverID, "keepRunning": keepRunning]
        case .stopAll(let projectID): ["kind": "stop_all", "projectId": projectID]
        }
        return LiveGoatCoreClientProjections.encodeJSON(step)
    }
}

struct ProjectServersPage: Decodable, Equatable, Sendable {
    var servers: [ProjectServerItem]
    var active: Int
    var canStopAll: Bool
    var readOnly: Bool
}

struct ProjectServerItem: Decodable, Equatable, Identifiable, Sendable {
    struct Action: Decodable, Equatable, Sendable {
        let action: String
        let available: Bool
        let confirm: String?
    }

    let id: String
    let name: String
    /// An address on the computer itself. It is copied and never opened here.
    let url: String?
    let address: String?
    let status: String
    let tone: String
    let reason: String?
    let exitCode: Int?
    let memoryMib: Int?
    let command: String
    let cwd: String
    let keepRunning: Bool
    let canKeep: Bool
    let actions: [Action]

    func action(_ name: String) -> Action? { actions.first { $0.action == name } }
}

struct ProjectServerOutput: Decodable, Equatable, Sendable {
    let text: String
    let isCut: Bool
}
