import Foundation

private let providerUnavailable = GoatCoreError.rpcFailure(message: "Provider accounts are unavailable on this machine.")
private let providerAuthDesktopOnly = GoatCoreError.rpcFailure(message: "Provider sign-in and log-out can only be changed from GOAT on desktop.")
private let expiredSignIn = GoatCoreError.rpcFailure(message: "This provider sign-in is no longer current.")

private struct ProviderUsageWindowWire: Decodable, Sendable {
    let id: String
    let kind: String?
    let label: String
    let usedPercent: Double
    let resetsAt: String?
    let windowDurationMins: Double?
    let restoresPercent: Double?
    let observedAt: String?
    let exhausted: Bool?
}

private struct ProviderResetCreditsWire: Decodable, Sendable {
    let availableCount: Int
    let expiresIn: String?
}

private struct ProviderUsageWire: Decodable, Sendable {
    let providerInstanceId: String?
    let checkedAt: String?
    let status: String?
    let statusDetail: String?
    let accountKey: String?
    let accountLabel: String?
    let plan: String?
    let releaseAt: String?
    let note: String?
    let zeroSpendCap: Bool?
    let windows: [ProviderUsageWindowWire]?
    let resetCredits: ProviderResetCreditsWire?
}

// GOAT 2 ServerProviderEntry carries probe and authFlow separately. Keep catalog provenance and
// account status separate from the login phase (a warning can mean a sign-in is needed).
private struct ProviderEntry: Decodable {
    struct Probe: Decodable {
        struct Auth: Decodable {
            let status: String
            let type, email: String?
            let canLogout: Bool?
        }
        let installed: Bool
        let status: String
        let auth: Auth
        let catalogFreshness: String?
        let checkedAt: String?
    }
    struct Setup: Decodable {
        let canAuthenticate: Bool
        let documentationUrl: String?
    }
    struct Manifest: Decodable { let catalogFreshness: String? }
    let instanceId, driver: String
    let displayName, authSourceInstanceId: String?
    let enabled: Bool
    let setup: Setup?
    let probe: Probe
    let capabilityManifest: Manifest?
    let authFlow: ProviderFlow?
    let usage: ProviderUsageWire?
    let usageLimits: ProviderUsageWire?

    var freshness: String? { capabilityManifest?.catalogFreshness ?? probe.catalogFreshness }

    var canUseAuth: Bool {
        enabled && probe.installed && probe.status != "disabled"
            && (freshness == nil || freshness == "live" || freshness == "curated_fallback"
                || probe.auth.status != "authenticated")
            && (authSourceInstanceId == nil || authSourceInstanceId == instanceId)
    }

    func account(canManageOnPhone: Bool) -> SettingsProviderAccount {
        let allowAuth = canManageOnPhone && canUseAuth
        return SettingsProviderAccount(instanceID: instanceId, driver: driver, displayName: displayName,
            enabled: enabled && probe.status != "disabled", installed: probe.installed,
            authStatus: probe.auth.status, authType: probe.auth.type, email: probe.auth.email,
            canLogout: allowAuth ? probe.auth.canLogout : false, canAuthenticate: allowAuth ? setup?.canAuthenticate : false,
            documentationURL: setup?.documentationUrl, modelRoute: nil,
            status: probe.status, freshness: freshness, authSourceInstanceID: authSourceInstanceId)
    }

    var auth: SettingsProviderAuthState {
        authFlow?.state ?? .init(instanceID: instanceId, phase: "idle", flowID: nil,
            authorizationURL: nil, message: nil, methods: nil, interaction: nil)
    }

    func toUsageLimitAccount(machineLabel: String) -> UsageLimitAccount? {
        let wire: ProviderUsageWire?
        if let u = usage, u.providerInstanceId == nil || u.providerInstanceId == instanceId {
            wire = u
        } else if let ul = usageLimits, ul.providerInstanceId == nil || ul.providerInstanceId == instanceId {
            wire = ul
        } else {
            wire = nil
        }
        guard let wire else { return nil }
        guard let providerKind = LiveGoatCoreClient.mapUsageProviderKind(driver)
            ?? LiveGoatCoreClient.mapUsageProviderKind(instanceId) else {
            return nil
        }
        let iso = ISO8601DateFormatter()
        let isoFrac = ISO8601DateFormatter()
        isoFrac.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        func parseDate(_ raw: String?) -> Date? {
            guard let raw = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else { return nil }
            return isoFrac.date(from: raw) ?? iso.date(from: raw)
        }
        var seenWindowIDs: Set<String> = []
        let windows: [UsageLimitWindow] = (wire.windows ?? []).compactMap { w in
            let wid = w.id.trimmingCharacters(in: .whitespacesAndNewlines)
            let wlabel = w.label.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !wid.isEmpty, !wlabel.isEmpty, w.usedPercent.isFinite, seenWindowIDs.insert(wid).inserted else {
                return nil
            }
            return UsageLimitWindow(
                id: wid,
                label: wlabel,
                usedPercent: min(100, max(0, w.usedPercent)),
                resetsAt: parseDate(w.resetsAt),
                windowDurationMins: w.windowDurationMins,
                kind: w.kind,
                restoresPercent: w.restoresPercent,
                observedAt: parseDate(w.observedAt),
                exhausted: w.exhausted
            )
        }
        let status: UsageLimitStatus = {
            if let s = wire.status?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
                switch s {
                case "ready", "ok", "available":
                    return windows.contains(where: { $0.exhausted == true || $0.usedPercent >= 100 }) ? .blocked : .ready
                case "blocked", "exhausted", "limited":
                    return .blocked
                case "paused":
                    return .paused
                case "reauth", "unauthenticated", "auth_required":
                    return .reauth
                case "unavailable":
                    return .unknown
                default:
                    break
                }
            }
            if probe.auth.status.lowercased() == "unauthenticated" { return .reauth }
            if !windows.isEmpty {
                return windows.contains(where: { $0.exhausted == true || $0.usedPercent >= 100 }) ? .blocked : .ready
            }
            return .unknown
        }()
        let accountID = wire.accountKey?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil ?? instanceId
        let name = displayName?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil
            ?? SettingsProviderAccountsSelection.label(driver: driver, instanceID: nil)
            ?? instanceId
        let email = wire.accountLabel?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil
            ?? probe.auth.email?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil
        let resetCredits = wire.resetCredits.map { rc in
            // Host exposes no mobile `consume_reset_credit` RPC; keep read-only (`canManage: false`).
            UsageResetCredits(availableCount: max(0, rc.availableCount), expiresIn: rc.expiresIn, canManage: false)
        }
        return UsageLimitAccount(
            id: accountID,
            provider: providerKind,
            name: name,
            email: email,
            plan: wire.plan?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil,
            status: status,
            releaseAt: parseDate(wire.releaseAt),
            note: wire.note?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil
                ?? wire.statusDetail?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil,
            windows: windows,
            resetCredits: resetCredits,
            signedInLabels: machineLabel.isEmpty ? [] : [machineLabel],
            sourceLabel: machineLabel.isEmpty ? nil : machineLabel,
            zeroSpendCap: wire.zeroSpendCap,
            checkedAt: parseDate(wire.checkedAt) ?? parseDate(probe.checkedAt)
        )
    }
}

private extension String {
    var nonEmptyOrNil: String? { isEmpty ? nil : self }
}

private struct ProviderFlow: Decodable {
    struct Method: Decodable {
        let id, name: String
        let canRemove: Bool?
    }
    struct Field: Decodable {
        let name, label: String
        let secret: Bool
    }
    private enum Phase: String, Decodable {
        case idle, starting, waiting, verifying, succeeded, failed, cancelled
    }
    private struct Interaction: Decodable {
        let value: SettingsProviderAuthInteraction
        enum Key: CodingKey { case type, id, url, requiresConsent, acceptsCallback, userCode, output, fields }

        init(from decoder: any Decoder) throws {
            let data = try decoder.container(keyedBy: Key.self)
            let id = try data.decode(String.self, forKey: .id)
            switch try data.decode(String.self, forKey: .type) {
            case "browser":
                value = .browser(id: id, url: try data.decode(String.self, forKey: .url),
                    requiresConsent: try data.decode(Bool.self, forKey: .requiresConsent),
                    acceptsCallback: try data.decodeIfPresent(Bool.self, forKey: .acceptsCallback) ?? false)
            case "deviceCode":
                value = .deviceCode(id: id, url: try data.decode(String.self, forKey: .url),
                    userCode: try data.decode(String.self, forKey: .userCode))
            case "terminal":
                value = .terminal(id: id, output: try data.decode(String.self, forKey: .output))
            case "credentials":
                value = .credentials(id: id, fields: try data.decode([Field].self, forKey: .fields).map {
                    .init(name: $0.name, label: $0.label, secret: $0.secret)
                })
            default: throw expiredSignIn
            }
        }
    }
    let instanceId: String
    private let phase: Phase
    let flowId, authorizationUrl, message: String?
    let methods: [Method]?
    private let interaction: Interaction?

    var state: SettingsProviderAuthState {
        .init(instanceID: instanceId, phase: phase.rawValue, flowID: flowId, authorizationURL: authorizationUrl,
            message: message, methods: methods?.map { .init(id: $0.id, name: $0.name, canRemove: $0.canRemove == true) },
            interaction: interaction?.value)
    }
}

private struct ProviderSnapshot: Sendable {
    let socketID: String
    let revision = UUID()
    let entries: [ProviderEntry]
    let environment: SettingsProviderEnvironment

    func entry(_ id: String) throws -> ProviderEntry {
        guard let entry = entries.first(where: { $0.instanceId == id }) else { throw providerUnavailable }
        return entry
    }
}

/// The host publishes a full list on subscribe_providers and after each change. A frame
/// marked with a machine belongs to a fleet peer, never to the directly paired phone host.
final class LiveProviderAccountsStore: @unchecked Sendable {
    private struct Frame: Decodable {
        let providers: [ProviderEntry]
    }

    private let lock = NSLock()
    private var snapshots: [String: ProviderSnapshot] = [:]

    func receive(_ root: [String: Any], environmentID: String, socketID: String, label: String,
                 scopes: Set<String>?, hostAllowsProviderAuth: Bool = false) {
        guard root["machine"] == nil || root["machine"] is NSNull else { return }
        guard let scopes, scopes.contains("orchestration:read"), !socketID.isEmpty,
              let data = try? JSONSerialization.data(withJSONObject: root),
              let frame = try? JSONDecoder().decode(Frame.self, from: data),
              Set(frame.providers.map(\.instanceId)).count == frame.providers.count,
              frame.providers.allSatisfy({ !$0.instanceId.isEmpty && !$0.driver.isEmpty &&
                  ($0.authFlow == nil || $0.authFlow?.instanceId == $0.instanceId) }) else {
            clear(environmentID)
            return
        }
        // `crates/goat2-host-ws/src/ws/phone_policy.rs:732-748` marks all `ProviderAuth*` mutations
        // (`provider_auth_start`, `respond`, `cancel`, `complete`, `logout`) as `LocalUiOnly` on
        // paired phones; only reads (`subscribe_providers`) and `refresh_providers` are permitted unless
        // a host explicitly advertises `"provider_auth"` in `phone_hello.hello.capabilities` (`P1-27`).
        let canManageOnPhone = hostAllowsProviderAuth && scopes.contains("providers:manage")
        let environment = SettingsProviderEnvironment(id: environmentID, label: label,
            canManageProviders: canManageOnPhone, canMutateProviderInstance: false,
            canRefreshProviders: true, canRemoveAuthMethod: false, supportsProviderInstancePreconditions: false,
            providerInstances: [:], providers: frame.providers.map { $0.account(canManageOnPhone: canManageOnPhone) })
        let snapshot = ProviderSnapshot(socketID: socketID, entries: frame.providers, environment: environment)
        lock.withLock { snapshots[environmentID] = snapshot }
    }

    func clear(_ environmentID: String) {
        lock.withLock { snapshots[environmentID] = nil }
    }

    fileprivate func snapshot(_ id: String) -> ProviderSnapshot? {
        lock.withLock { snapshots[id] }
    }

    func usageLimits(for environmentID: String, machineLabel: String) -> [UsageLimitAccount] {
        guard let snap = snapshot(environmentID) else { return [] }
        return snap.entries.compactMap { $0.toUsageLimitAccount(machineLabel: machineLabel) }
    }
}

extension LiveGoatCoreClientFrames {
    func receiveProviderAccounts(_ root: [String: Any], environmentID: String, socketID: String, label: String) {
        guard root["type"] as? String == "providers" else { return }
        let hello = botSettings.snapshot(for: environmentID)
        // `provider_auth_*` frames are `LocalUiOnly` on paired phone sockets (`phone_policy.rs:735-739`);
        // require an explicit `"provider_auth"` capability advertisement rather than defaulting open.
        let hostAllowsProviderAuth = livePreview.hasCapability("provider_auth", for: environmentID)
        providerAccountsStore.receive(root, environmentID: environmentID, socketID: socketID,
            label: label, scopes: hello.scopes, hostAllowsProviderAuth: hostAllowsProviderAuth)
    }
}

extension LiveGoatCoreClient {
    public var canLoadProviderAccounts: Bool {
        let machines = lock.withLock { Array(pairedMachines.keys) }
        return machines.contains { (try? providerSnapshot($0)) != nil }
    }

    private func providerSnapshot(_ id: String) throws -> ProviderSnapshot {
        let socket = try lock.withLock {
            guard pairedMachines[id] != nil, connectionStatusByEnv[id] == .online,
                  !revokedEnvIDs.contains(id), let socket = socketIDByEnv[id] else {
                throw GoatCoreError.environmentOffline(environmentID: id)
            }
            return socket
        }
        let hello = frames.botSettings.snapshot(for: id)
        let expectedManage = frames.livePreview.hasCapability("provider_auth", for: id)
            && (hello.scopes?.contains("providers:manage") == true)
        guard hello.phoneHelloReceived, hello.scopes?.contains("orchestration:read") == true,
              let value = frames.providerAccountsStore.snapshot(id), value.socketID == socket,
              value.environment.canManageProviders == expectedManage
        else { throw providerUnavailable }
        return value
    }

    public func loadProviderAccounts(environmentID: String) async throws -> SettingsProviderEnvironment {
        try providerSnapshot(environmentID).environment
    }

    // Register synchronously before reading the initial snapshot so disconnects, permission
    // updates, or providers frames cannot be missed before the task begins awaiting.
    private func watchProviders<Value: Equatable & Sendable>(
        _ environmentID: String, select: @Sendable @escaping (ProviderSnapshot) throws -> Value
    ) throws -> AsyncThrowingStream<Value, any Error> {
        let (signals, signalContinuation) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        nonisolated(unsafe) let observer = NotificationCenter.default.addObserver(
            forName: .goatLiveWorkspaceDidChange, object: nil, queue: nil
        ) { _ in
            signalContinuation.yield(())
        }
        let initial: ProviderSnapshot
        let first: Value
        do {
            initial = try providerSnapshot(environmentID)
            first = try select(initial)
        } catch {
            NotificationCenter.default.removeObserver(observer)
            signalContinuation.finish()
            throw error
        }
        let (stream, continuation) = AsyncThrowingStream<Value, any Error>.makeStream(bufferingPolicy: .bufferingNewest(1))
        continuation.yield(first)
        let task = Task { [weak self] in
            do {
                var previous = first
                for await _ in signals {
                    guard let self, !Task.isCancelled else { break }
                    let current = try self.providerSnapshot(environmentID)
                    guard current.socketID == initial.socketID else { throw providerUnavailable }
                    let next = try select(current)
                    if previous != next {
                        previous = next
                        continuation.yield(next)
                    }
                }
                continuation.finish()
            } catch { continuation.finish(throwing: error) }
        }
        continuation.onTermination = { _ in
            NotificationCenter.default.removeObserver(observer)
            signalContinuation.finish()
            task.cancel()
        }
        return stream
    }

    public func subscribeProviderAccounts(environmentID: String) async throws -> AsyncThrowingStream<SettingsProviderEnvironment, any Error> {
        try watchProviders(environmentID) { $0.environment }
    }

    public func subscribeProviderAuth(environmentID: String, instanceID: String) async throws -> AsyncThrowingStream<SettingsProviderAuthState, any Error> {
        try watchProviders(environmentID) { try $0.entry(instanceID).auth }
    }

    private func providerAuth(
        _ method: String, environmentID: String, instanceID: String,
        flowID: String? = nil, interactionID: String? = nil, fields: [String: Any] = [:]
    ) async throws -> SettingsProviderAuthState {
        struct Result: Decodable { let authState: ProviderFlow }
        var params = fields
        params["instanceId"] = instanceID
        params["flowId"] = flowID
        params["interactionId"] = interactionID
        let payload = try JSONSerialization.data(withJSONObject: params)
        try Task.checkCancellation()
        let before = try providerSnapshot(environmentID)
        guard before.environment.canManageProviders else {
            throw frames.livePreview.hasCapability("provider_auth", for: environmentID)
                ? providerUnavailable
                : providerAuthDesktopOnly
        }
        let entry = try before.entry(instanceID)
        guard entry.canUseAuth else { throw providerUnavailable }
        if let flowID {
            guard !flowID.isEmpty, entry.auth.flowID == flowID,
                  interactionID == nil || entry.auth.interaction?.id == interactionID else { throw expiredSignIn }
        }
        if method == "provider_auth_start", entry.setup?.canAuthenticate != true && entry.driver != "acpRegistry" {
            throw providerUnavailable
        }
        if method == "provider_auth_logout", !(entry.probe.auth.canLogout ?? entry.setup?.canAuthenticate ?? false) {
            throw providerUnavailable
        }
        let raw: String?
        do {
            raw = try await performCanonicalRPC(environmentID: environmentID, method: method,
                paramsJSON: String(decoding: payload, as: UTF8.self), clientRequestID: UUID().uuidString)
        } catch {
            try Task.checkCancellation()
            // Host errors for terminal input, credentials and callback URLs can echo secrets.
            throw GoatCoreError.rpcFailure(message: "Could not update provider sign-in.")
        }
        try Task.checkCancellation()
        let after = try providerSnapshot(environmentID)
        guard after.socketID == before.socketID, after.environment.canManageProviders,
              let raw, let result = try? JSONDecoder().decode(Result.self, from: Data(raw.utf8)),
              result.authState.instanceId == instanceID else { throw expiredSignIn }
        let current = try after.entry(instanceID)
        let next = result.authState.state
        let sameFlowAdvanced = next.flowID != nil && current.auth.flowID == next.flowID
        guard current.driver == entry.driver,
              method == "provider_auth_logout" || current.canUseAuth,
              current.authSourceInstanceId == entry.authSourceInstanceId,
              current.auth == entry.auth || current.auth == next || sameFlowAdvanced,
              flowID == nil || next.flowID == nil || next.flowID == flowID else { throw expiredSignIn }
        return next
    }

    public func startProviderAuth(environmentID: String, instanceID: String, methodID: String?) async throws -> SettingsProviderAuthState {
        try await providerAuth("provider_auth_start", environmentID: environmentID, instanceID: instanceID,
            fields: methodID.map { ["methodId": $0] } ?? [:])
    }

    public func respondProviderAuth(environmentID: String, instanceID: String, flowID: String,
                                    interactionID: String, response: SettingsProviderAuthResponse) async throws -> SettingsProviderAuthState {
        let before = try providerSnapshot(environmentID)
        guard before.environment.canManageProviders else {
            throw frames.livePreview.hasCapability("provider_auth", for: environmentID)
                ? providerUnavailable
                : providerAuthDesktopOnly
        }
        let wire: [String: Any]
        let auth = try before.entry(instanceID).auth
        switch (auth.interaction, response) {
        case (.browser, .browserAccept): wire = ["type": "browser", "action": "accept"]
        case (.terminal, let .terminal(data)): wire = ["type": "terminal", "data": data]
        case (.credentials, let .credentials(values)): wire = ["type": "credentials", "values": values]
        default: throw expiredSignIn
        }
        return try await providerAuth("provider_auth_respond", environmentID: environmentID, instanceID: instanceID,
            flowID: flowID, interactionID: interactionID, fields: ["response": wire])
    }

    public func completeProviderAuth(environmentID: String, instanceID: String, flowID: String, callbackURL: String) async throws -> SettingsProviderAuthState {
        try await providerAuth("provider_auth_complete", environmentID: environmentID, instanceID: instanceID,
            flowID: flowID, fields: ["callbackUrl": callbackURL])
    }

    public func cancelProviderAuth(environmentID: String, instanceID: String, flowID: String) async throws -> SettingsProviderAuthState {
        try await providerAuth("provider_auth_cancel", environmentID: environmentID, instanceID: instanceID, flowID: flowID)
    }

    public func logoutProviderAuth(environmentID: String, instanceID: String) async throws -> SettingsProviderAuthState {
        try await providerAuth("provider_auth_logout", environmentID: environmentID, instanceID: instanceID)
    }

    public func refreshProviderStatus(environmentID: String, instanceID: String, fresh: Bool, refreshModels: Bool) async throws -> SettingsProviderEnvironment {
        let before = try providerSnapshot(environmentID)
        let entry = try before.entry(instanceID)
        guard entry.enabled else { throw providerUnavailable }
        // refresh_providers is itself a fresh probe. The host queues a full providers frame
        // before command_result (docs/part2/provider-wire.md).
        guard fresh || refreshModels else { return before.environment }
        let params = LiveGoatCoreClientProjections.encodeJSON(["instanceId": instanceID, "refreshModels": refreshModels])
        _ = try await performCanonicalRPC(environmentID: environmentID, method: "refresh_providers",
            paramsJSON: params, clientRequestID: UUID().uuidString)
        let after = try providerSnapshot(environmentID)
        guard after.socketID == before.socketID, after.revision != before.revision else { throw providerUnavailable }
        return after.environment
    }

    public func removeProviderAuthMethod(environmentID: String, instanceID: String, methodID: String) async throws -> SettingsProviderAuthState {
        throw GoatCoreError.remoteOutdated
    }

    public func mutateProviderInstance(environmentID: String, mutation: SettingsProviderInstanceMutation) async throws -> SettingsProviderEnvironment {
        throw providerUnavailable
    }
}
