import Foundation

/// Explicit Preview fixtures for the RN provider account route; never used as a live fallback.
final class PreviewProviderAccountsBacking: @unchecked Sendable {
    let lock = NSLock()
    var environment = SettingsProviderEnvironment(
        id: "studio", label: "Studio", canManageProviders: true, canMutateProviderInstance: true,
        canRefreshProviders: true, canRemoveAuthMethod: true, supportsProviderInstancePreconditions: true,
        providerInstances: ["codex": .object(["driver": .string("codex"), "config": .object([:])])],
        providers: [SettingsProviderAccount(instanceID: "codex", driver: "codex", displayName: "Codex", enabled: true,
                                           installed: true, authStatus: "unauthenticated", authType: nil, email: nil,
                                           canLogout: true, canAuthenticate: true, documentationURL: nil, modelRoute: "default")]
    )
    init(machine: MachineSummary? = nil) {
        guard let machine else { return }
        if machine.id == "mac-studio" {
            environment = SettingsProviderEnvironment(
                id: "mac-studio", label: "Mac Studio", canManageProviders: true, canMutateProviderInstance: true,
                canRefreshProviders: true, canRemoveAuthMethod: true, supportsProviderInstancePreconditions: true,
                providerInstances: ["codex": .object(["driver": .string("codex"), "config": .object([:])]),
                                    "codex-shared": .object(["driver": .string("codex"), "config": .object([:])])],
                providers: [
                    SettingsProviderAccount(instanceID: "codex", driver: "codex", displayName: "Codex", enabled: true,
                        installed: true, authStatus: "unauthenticated", authType: nil, email: nil, canLogout: true,
                        canAuthenticate: true, documentationURL: nil, modelRoute: nil, status: "needs_auth"),
                    SettingsProviderAccount(instanceID: "codex-shared", driver: "codex", displayName: "Shared Codex", enabled: true,
                        installed: true, authStatus: "unauthenticated", authType: nil, email: nil, canLogout: true,
                        canAuthenticate: true, documentationURL: nil, modelRoute: nil, status: "needs_auth", authSourceInstanceID: "codex")
                ], isOutdated: false)
        } else {
            environment = SettingsProviderEnvironment(
                id: machine.id, label: machine.name, canManageProviders: false, canMutateProviderInstance: false,
                canRefreshProviders: false, canRemoveAuthMethod: false, supportsProviderInstancePreconditions: false,
                providerInstances: [:], providers: [], isOutdated: false)
        }
    }
    var createRequests: [String: (id: String, instance: SettingsProviderJSONValue, conflict: Bool)] = [:]
    var states: [String: SettingsProviderAuthState] = [:]
    var lastRefresh: (fresh: Bool, refreshModels: Bool)?
    func check(_ environmentID: String, _ instanceID: String? = nil) throws {
        guard environmentID == environment.id else { throw GoatCoreError.environmentOffline(environmentID: environmentID) }
        if let instanceID, !environment.providers.contains(where: { $0.instanceID == instanceID }) {
            throw GoatCoreError.rpcFailure(message: "Preview provider not found")
        }
    }
    func state(_ instanceID: String) -> SettingsProviderAuthState {
        states[instanceID] ?? .init(instanceID: instanceID, phase: "idle", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
    }
}

extension PreviewGoatCoreClient {
    public var canLoadProviderAccounts: Bool { true }
    public func loadProviderAccounts(environmentID: String) async throws -> SettingsProviderEnvironment {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        return try providerAccounts.lock.withLock { try providerAccounts.check(environmentID); return providerAccounts.environment }
    }
    public func subscribeProviderAuth(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        let state = try providerAccounts.lock.withLock { try providerAccounts.check(environmentID, instanceID); return providerAccounts.state(instanceID) }
        return AsyncThrowingStream { continuation in continuation.yield(state); continuation.finish() }
    }
    public func startProviderAuth(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        return try providerAccounts.lock.withLock {
            try providerAccounts.check(environmentID, instanceID)
            let state = SettingsProviderAuthState(instanceID: instanceID, phase: "waiting", flowID: "preview", authorizationURL: nil,
                message: "Preview sign-in", methods: [], interaction: .credentials(id: "preview", fields: []))
            providerAccounts.states[instanceID] = state
            return state
        }
    }
    public func respondProviderAuth(environmentID: String, instanceID: String, flowID: String, interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        try providerAccounts.lock.withLock {
            try providerAccounts.check(environmentID, instanceID)
            let current = providerAccounts.state(instanceID)
            guard current.flowID == flowID, current.interaction?.id == interactionID else {
                throw GoatCoreError.rpcFailure(message: "Preview sign-in expired")
            }
            switch (current.interaction, response) {
            case (.some(.credentials(_, _)), .credentials(_)), (.some(.terminal(_, _)), .terminal(_)), (.some(.browser(_, _, _, _)), .browserAccept): break
            default: throw GoatCoreError.rpcFailure(message: "Unexpected preview sign-in response")
            }
        }
        return try await completeProviderAuth(environmentID: environmentID, instanceID: instanceID, flowID: flowID, callbackURL: "")
    }
    public func completeProviderAuth(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        return try providerAccounts.lock.withLock {
            try providerAccounts.check(environmentID, instanceID)
            guard providerAccounts.state(instanceID).flowID == flowID else { throw GoatCoreError.rpcFailure(message: "Preview sign-in expired") }
            let state = SettingsProviderAuthState(instanceID: instanceID, phase: "succeeded", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
            providerAccounts.states[instanceID] = state
            if let index = providerAccounts.environment.providers.firstIndex(where: { $0.instanceID == instanceID }) {
                providerAccounts.environment.providers[index].authStatus = "authenticated"
                for dependent in providerAccounts.environment.providers.indices where providerAccounts.environment.providers[dependent].authSourceInstanceID == instanceID {
                    providerAccounts.environment.providers[dependent].status = "ready"
                }
            }
            return state
        }
    }
    public func cancelProviderAuth(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        return try providerAccounts.lock.withLock {
            try providerAccounts.check(environmentID, instanceID)
            guard providerAccounts.state(instanceID).flowID == flowID else { throw GoatCoreError.rpcFailure(message: "Preview sign-in expired") }
            let state = SettingsProviderAuthState(instanceID: instanceID, phase: "cancelled", flowID: nil, authorizationURL: nil, message: "Sign-in cancelled.", methods: [], interaction: nil)
            providerAccounts.states[instanceID] = state
            return state
        }
    }
    public func logoutProviderAuth(environmentID: String, instanceID: String) async throws -> SettingsProviderAuthState {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        return try providerAccounts.lock.withLock {
            try providerAccounts.check(environmentID, instanceID)
            let state = SettingsProviderAuthState(instanceID: instanceID, phase: "idle", flowID: nil, authorizationURL: nil, message: nil, methods: [], interaction: nil)
            providerAccounts.states[instanceID] = state
            if let index = providerAccounts.environment.providers.firstIndex(where: { $0.instanceID == instanceID }) {
                providerAccounts.environment.providers[index].authStatus = "unauthenticated"
                for dependent in providerAccounts.environment.providers.indices where providerAccounts.environment.providers[dependent].authSourceInstanceID == instanceID {
                    providerAccounts.environment.providers[dependent].status = "needs_auth"
                }
            }
            return state
        }
    }
    public func removeProviderAuthMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        return try providerAccounts.lock.withLock {
            try providerAccounts.check(environmentID, instanceID)
            throw GoatCoreError.rpcFailure(message: "Preview method not found")
        }
    }
    public func mutateProviderInstance(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        return try providerAccounts.lock.withLock {
            try providerAccounts.check(environmentID)
            switch mutation {
            case let .create(id, instance, requestID):
                if let prior = providerAccounts.createRequests[requestID] {
                    guard prior.id == id, prior.instance == instance else { throw GoatCoreError.rpcFailure(message: "Preview request ID reused") }
                    if prior.conflict { throw LiveStructuredRPCError(reason: "instance_exists", message: "Preview account already exists") }
                    return providerAccounts.environment
                }
                if providerAccounts.environment.providerInstances.keys.contains(where: { $0.caseInsensitiveCompare(id) == .orderedSame }) {
                    providerAccounts.createRequests[requestID] = (id, instance, true)
                    throw LiveStructuredRPCError(reason: "instance_exists", message: "Preview account already exists")
                }
                guard case let .object(fields) = instance, case let .string(driver)? = fields["driver"] else { throw GoatCoreError.rpcFailure(message: "Invalid preview account") }
                providerAccounts.environment.providerInstances[id] = instance
                providerAccounts.createRequests[requestID] = (id, instance, false)
                let name: String? = if case let .string(value)? = fields["displayName"] { value } else { nil }
                let accountName: String? = if case let .string(value)? = fields["accountName"] { value } else { nil }
                providerAccounts.environment.providers.append(.init(instanceID: id, driver: driver, displayName: name, enabled: true,
                    installed: true, authStatus: "unknown", authType: nil, email: nil, canLogout: nil, canAuthenticate: true,
                    documentationURL: nil, modelRoute: nil, accountName: accountName))
            case let .upsert(id, instance, expected):
                guard let old = providerAccounts.environment.providerInstances[id], expected == nil || expected == old else { throw GoatCoreError.rpcFailure(message: "Settings changed on another device.") }
                providerAccounts.environment.providerInstances[id] = instance
                if let index = providerAccounts.environment.providers.firstIndex(where: { $0.instanceID == id }), case let .object(fields) = instance {
                    providerAccounts.environment.providers[index].displayName = if case let .string(value)? = fields["displayName"] { value } else { nil }
                    if case let .object(config)? = fields["config"], case let .string(route)? = config["modelRoute"] {
                        providerAccounts.environment.providers[index].modelRoute = route
                    } else { providerAccounts.environment.providers[index].modelRoute = nil }
                }
            case let .remove(id):
                guard providerAccounts.environment.providerInstances[id] != nil else { throw GoatCoreError.rpcFailure(message: "Preview account not found") }
                providerAccounts.environment.providerInstances.removeValue(forKey: id)
                providerAccounts.environment.providers.removeAll { $0.instanceID == id }
            }
            return providerAccounts.environment
        }
    }
    public func refreshProviderStatus(environmentID: String, instanceID: String, fresh: Bool, refreshModels: Bool) async throws -> SettingsProviderEnvironment {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        return try providerAccounts.lock.withLock {
            try providerAccounts.check(environmentID, instanceID)
            providerAccounts.lastRefresh = (fresh: fresh, refreshModels: refreshModels)
            return providerAccounts.environment
        }
    }
    public func setProviderAccountAccent(environmentID: String, instanceID: String, accentColor: String?) async throws {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        try providerAccounts.lock.withLock {
            try providerAccounts.check(environmentID, instanceID)
            guard let index = providerAccounts.environment.providers.firstIndex(where: { $0.instanceID == instanceID }) else { return }
            providerAccounts.environment.providers[index].accentColor = ProviderAccentPalette.normalized(accentColor)
        }
    }
    public func subscribeProviderAccounts(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        let providerAccounts = workspaceProviderAccounts[environmentID] ?? self.providerAccounts
        try checkForcedError()
        let environment = try providerAccounts.lock.withLock { try providerAccounts.check(environmentID); return providerAccounts.environment }
        return AsyncThrowingStream { $0.yield(environment); $0.finish() }
    }
}
