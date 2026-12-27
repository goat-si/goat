import Foundation

extension Notification.Name {
    /// Main queue. The object is the environment ID of a computer that started or stopped offering project servers.
    static let goatProjectServersDidChange = Notification.Name("si.goat.native.projectServersDidChange")
}

/// Sends `project_server_*` commands to a computer this phone reaches itself.
protocol GoatProjectServersClientProtocol: Sendable {
    func runsProjectServers(environmentID: String) async -> Bool
    /// Returns the `projectServers` answer as JSON.
    func sendProjectServerCommand(environmentID: String, command: ProjectServerCommand, clientRequestID: String) async throws -> String
}

struct ProjectServersFailure: Error, Equatable, Sendable {
    let message: String
    /// The code of the computer's error. Nil when no answer came.
    var code: String?
    /// This phone itself found the problem, so the message says all there is.
    var isLocal = false
}

extension LiveGoatCoreClient: GoatProjectServersClientProtocol {
    /// A server may take 4 seconds to end and 10 to listen again, and others may be stopped before it (goat2-client settingsCommands.ts).
    private static let projectServerStepTimeoutMs: UInt64 = 40_000

    func runsProjectServers(environmentID: String) async -> Bool {
        frames.catalog.runsProjectServers(environmentID: environmentID)
    }

    func sendProjectServerCommand(environmentID: String, command: ProjectServerCommand, clientRequestID: String) async throws -> String {
        let isSlow = ["project_server_action", "project_server_stop_all"].contains(command.method)
        let raw: String?
        do {
            raw = try await performCanonicalRPCWithStructuredError(
                environmentID: environmentID, method: command.method, paramsJSON: command.paramsJSON, clientRequestID: clientRequestID,
                timeoutMs: isSlow ? Self.projectServerStepTimeoutMs : Self.defaultRpcTimeoutMs
            )
        } catch let error as LiveStructuredRPCError {
            throw ProjectServersFailure(message: error.message, code: error.reason)
        } catch {
            throw ProjectServersFailure(message: error.localizedDescription)
        }
        guard let answer = LiveGoatCoreClientProjections.parseJSONObject(raw)?["projectServers"] as? [String: Any] else {
            throw ProjectServersFailure(message: ProjectServersText.unreadable(), isLocal: true)
        }
        return LiveGoatCoreClientProjections.encodeJSON(answer)
    }
}

extension CutoverGatedGoatCoreClient: GoatProjectServersClientProtocol {
    func runsProjectServers(environmentID: String) async -> Bool {
        let runs = try? await gated("reading project servers") { underlying in
            await (underlying as? any GoatProjectServersClientProtocol)?.runsProjectServers(environmentID: environmentID) ?? false
        }
        return runs ?? false
    }

    func sendProjectServerCommand(environmentID: String, command: ProjectServerCommand, clientRequestID: String) async throws -> String {
        try await gated("sending a project server command") { underlying in
            guard let client = underlying as? any GoatProjectServersClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "sendProjectServerCommand")
            }
            return try await client.sendProjectServerCommand(
                environmentID: environmentID, command: command, clientRequestID: clientRequestID
            )
        }
    }
}
