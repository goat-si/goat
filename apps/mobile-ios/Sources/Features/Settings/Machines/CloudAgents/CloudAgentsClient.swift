import Foundation

extension Notification.Name {
    /// Main queue. The object is the environment ID of a machine that started or stopped offering cloud agents.
    static let goatCloudAgentsDidChange = Notification.Name("si.goat.native.cloudAgentsDidChange")
}

/// Sends `cloud_agent` steps to a machine this phone reaches itself.
protocol GoatCloudAgentsClientProtocol: Sendable {
    func runsCloudAgents(environmentID: String) async -> Bool
    /// Returns the `cloudAgent` answer as JSON.
    func sendCloudAgentStep(environmentID: String, requestJSON: String, clientRequestID: String) async throws -> String
    /// The machine's projects that have a repository.
    func cloudAgentProjects(environmentID: String) async -> [CloudStartProject]
}

extension GoatCloudAgentsClientProtocol {
    func cloudAgentProjects(environmentID: String) async -> [CloudStartProject] { [] }
}

struct CloudAgentsFailure: Error, Equatable, Sendable {
    let message: String
    /// The code of the computer's error. Nil when no answer came.
    var code: String?
}

extension LiveGoatCoreClient: GoatCloudAgentsClientProtocol {
    /// The computer gives a provider 20 seconds.
    private static let cloudAgentTimeoutMs: UInt64 = 30_000

    func runsCloudAgents(environmentID: String) async -> Bool {
        frames.catalog.runsCloudAgents(environmentID: environmentID)
    }

    func cloudAgentProjects(environmentID: String) async -> [CloudStartProject] {
        frames.catalog.liveProjects(environmentID: environmentID).filter { !$0.isArchived && !$0.isScratch }.compactMap { project in
            project.repositoryIdentity.map { CloudStartProject(id: project.id, title: project.title, repository: $0) }
        }
    }

    func sendCloudAgentStep(environmentID: String, requestJSON: String, clientRequestID: String) async throws -> String {
        guard let request = LiveGoatCoreClientProjections.parseJSONObject(requestJSON) else {
            throw CloudAgentsFailure(message: CloudAgentsText.notSent(), code: "invalid_request")
        }
        let raw: String?
        do {
            raw = try await performCanonicalRPCWithStructuredError(
                environmentID: environmentID,
                method: "cloud_agent",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": request]),
                clientRequestID: clientRequestID,
                timeoutMs: Self.cloudAgentTimeoutMs
            )
        } catch let error as LiveStructuredRPCError {
            throw CloudAgentsFailure(message: error.message, code: error.reason)
        } catch {
            throw CloudAgentsFailure(message: error.localizedDescription)
        }
        guard let answer = LiveGoatCoreClientProjections.parseJSONObject(raw)?["cloudAgent"] as? [String: Any] else {
            throw CloudAgentsFailure(message: CloudAgentsText.unreadable())
        }
        return LiveGoatCoreClientProjections.encodeJSON(answer)
    }
}

extension CutoverGatedGoatCoreClient: GoatCloudAgentsClientProtocol {
    func runsCloudAgents(environmentID: String) async -> Bool {
        let runs = try? await gated("reading cloud agents") { underlying in
            await (underlying as? any GoatCloudAgentsClientProtocol)?.runsCloudAgents(environmentID: environmentID) ?? false
        }
        return runs ?? false
    }

    func cloudAgentProjects(environmentID: String) async -> [CloudStartProject] {
        let projects = try? await gated("reading projects for a cloud agent") { underlying in
            await (underlying as? any GoatCloudAgentsClientProtocol)?.cloudAgentProjects(environmentID: environmentID) ?? []
        }
        return projects ?? []
    }

    func sendCloudAgentStep(environmentID: String, requestJSON: String, clientRequestID: String) async throws -> String {
        try await gated("sending a cloud agent step") { underlying in
            guard let client = underlying as? any GoatCloudAgentsClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "sendCloudAgentStep")
            }
            return try await client.sendCloudAgentStep(
                environmentID: environmentID, requestJSON: requestJSON, clientRequestID: clientRequestID
            )
        }
    }
}
