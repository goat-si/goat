import Foundation

extension LiveGoatCoreClient: SecretProvidersClient {
    private func secretProvidersTarget(_ place: SecretProvidersPlace) throws -> (environmentID: String, machine: [String: Any]?) {
        switch place {
        case .machine(let id): return (id, nil)
        case .thread(let id):
            let target = try resolveReadPageTarget(threadID: id, machineID: nil)
            return (target.transportEnvironmentID, target.remoteMachineWire)
        }
    }

    func canLoadSecretProviders(at place: SecretProvidersPlace) -> Bool {
        guard let target = try? secretProvidersTarget(place),
              let route = try? resolveCanonicalRPCRoute(environmentID: target.environmentID, method: "secret_providers", paramsJSON: "{}") else { return false }
        // The machine that takes the frame says so, also for a machine behind it.
        return SecretIntakeCapability.shared.takesSecretProviders(route.transportEnvironmentID)
    }

    func secretProviders(_ call: SecretProvidersCall, at place: SecretProvidersPlace) async throws -> SecretProvidersReply {
        guard canLoadSecretProviders(at: place) else {
            let isConnected = (try? secretProvidersTarget(place)).map { target in lock.withLock { socketIDByEnv[target.environmentID] != nil } } ?? false
            throw isConnected ? SecretProvidersProblem.notSupported : .offline
        }
        do {
            let target = try secretProvidersTarget(place)
            var params: [String: Any] = ["request": call.wire]
            if let machine = target.machine { params["machine"] = machine }
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: target.environmentID, method: "secret_providers", paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString, timeoutMs: call.timeoutMs
            )
            guard let reply = SecretProvidersReply.parse(raw) else { throw SecretProvidersProblem.failed }
            return reply
        } catch { throw SecretProvidersProblem(error) }
    }
}

extension CutoverGatedGoatCoreClient: SecretProvidersClient {
    func canLoadSecretProviders(at place: SecretProvidersPlace) -> Bool {
        (readyForwardingTarget as? any SecretProvidersClient)?.canLoadSecretProviders(at: place) ?? false
    }

    func secretProviders(_ call: SecretProvidersCall, at place: SecretProvidersPlace) async throws -> SecretProvidersReply {
        try await gated("1Password accounts") { client in
            guard let providers = client as? any SecretProvidersClient else { throw SecretProvidersProblem.notSupported }
            return try await providers.secretProviders(call, at: place)
        }
    }
}

extension DeferredLiveGoatCoreClient: SecretProvidersClient {
    func canLoadSecretProviders(at place: SecretProvidersPlace) -> Bool {
        (resolvedClientIfReady() as? any SecretProvidersClient)?.canLoadSecretProviders(at: place) ?? false
    }

    func secretProviders(_ call: SecretProvidersCall, at place: SecretProvidersPlace) async throws -> SecretProvidersReply {
        guard let providers = resolveForPenPairing() as? any SecretProvidersClient else { throw SecretProvidersProblem.notSupported }
        return try await providers.secretProviders(call, at: place)
    }
}
