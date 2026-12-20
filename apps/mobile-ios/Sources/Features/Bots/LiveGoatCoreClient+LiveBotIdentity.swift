import Foundation

extension LiveGoatCoreClient {
    /// A live bot ID must name its host. Never resolve an unscoped ID to the active machine.
    func liveBotEnvironmentID(botID: String) throws -> String {
        guard let scoped = HostScopedThreadID.parse(botID) else {
            throw GoatCoreError.rpcFailure(message: "GOAT Bot has no computer identity")
        }
        return scoped.environmentID
    }
}
