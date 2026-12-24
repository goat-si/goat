import Foundation

/// Sends `cloud_agent` steps to a machine this phone reaches itself.
protocol GoatCloudAgentsClientProtocol: Sendable {
    func runsCloudAgents(environmentID: String) async -> Bool
    /// Returns the `cloudAgent` answer as JSON.
    func sendCloudAgentStep(environmentID: String, requestJSON: String, clientRequestID: String) async throws -> String
}

struct CloudAgentsFailure: Error, Equatable, Sendable {
    let message: String
    /// The computer gave a definite answer. Without one, nobody knows whether a step happened.
    let isDefinite: Bool
}

extension LiveGoatCoreClient: GoatCloudAgentsClientProtocol {
    /// The computer gives a provider 20 seconds.
    private static let cloudAgentTimeoutMs: UInt64 = 30_000

    func runsCloudAgents(environmentID: String) async -> Bool {
        frames.catalog.runsCloudAgents(environmentID: environmentID)
    }

    func sendCloudAgentStep(environmentID: String, requestJSON: String, clientRequestID: String) async throws -> String {
        guard let request = LiveGoatCoreClientProjections.parseJSONObject(requestJSON) else {
            throw CloudAgentsFailure(message: CloudAgentsText.notSent(), isDefinite: true)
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
            throw CloudAgentsFailure(message: error.message, isDefinite: CloudAgentsRules.core.isDefinite(error.reason))
        } catch {
            throw CloudAgentsFailure(message: error.localizedDescription, isDefinite: false)
        }
        guard let answer = LiveGoatCoreClientProjections.parseJSONObject(raw)?["cloudAgent"] as? [String: Any] else {
            throw CloudAgentsFailure(message: CloudAgentsText.unreadable(), isDefinite: false)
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
