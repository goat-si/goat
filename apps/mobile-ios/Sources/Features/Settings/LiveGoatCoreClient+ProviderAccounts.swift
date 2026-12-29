import Foundation

private var providerUnavailable: GoatCoreError {
    .rpcFailure(message: GoatL10n.sourceText("Provider accounts are unavailable on this machine."))
}
private var providerAuthDesktopOnly: GoatCoreError {
    .rpcFailure(message: GoatL10n.sourceText("Provider sign-in and log-out can only be changed from GOAT on desktop."))
}
private var expiredSignIn: GoatCoreError {
    .rpcFailure(message: GoatL10n.sourceText("This provider sign-in is no longer current."))
}
private var providerAccountsDesktopOnly: GoatCoreError {
    .rpcFailure(message: ProviderAccountL10n.text("Provider accounts can only be changed from GOAT on desktop.", "공급자 계정은 데스크톱의 GOAT에서만 변경할 수 있습니다."))
}
private var defaultAccountStays: GoatCoreError {
    .rpcFailure(message: ProviderAccountL10n.text("The built-in account cannot be removed.", "기본 계정은 제거할 수 없습니다."))
}
/// The hello capability of a host that lets a phone add, edit and remove provider accounts. No host sends it yet:
/// `phone_policy.rs` answers these frames only on the computer itself.
private let providerInstancesCapability = "provider_instances"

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
        let message: String?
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
    let displayName, accountName, authSourceInstanceId, acpAgentId: String?
    let enabled: Bool
    let setup: Setup?
    let probe: Probe
    let capabilityManifest: Manifest?
    let authFlow: ProviderFlow?
    let usage: ProviderUsageWire?
    let usageLimits: ProviderUsageWire?
    let shareActiveThreadMcp: Bool?

    var freshness: String? { capabilityManifest?.catalogFreshness ?? probe.catalogFreshness }

    var canUseAuth: Bool {
        enabled && probe.installed && probe.status != "disabled"
            && (freshness == nil || freshness == "live" || freshness == "curated_fallback"
                || probe.auth.status != "authenticated")
            && (authSourceInstanceId == nil || authSourceInstanceId == instanceId)
    }

    func account(canManageOnPhone: Bool, accent: String?, hostAccent: String?, configuredKeys: [String]) -> SettingsProviderAccount {
        let allowAuth = canManageOnPhone && canUseAuth
        return SettingsProviderAccount(instanceID: instanceId, driver: driver, displayName: displayName,
            enabled: enabled && probe.status != "disabled", installed: probe.installed,
            authStatus: probe.auth.status, authType: probe.auth.type, email: probe.auth.email,
            canLogout: allowAuth ? probe.auth.canLogout : false, canAuthenticate: allowAuth ? setup?.canAuthenticate : false,
            documentationURL: setup?.documentationUrl, modelRoute: nil,
            status: probe.status, message: probe.message, freshness: freshness, authSourceInstanceID: authSourceInstanceId, accountName: accountName,
            accentColor: accent, hasHostAccent: hostAccent != nil, configuredKeys: configuredKeys,
            shareActiveThreadMcp: driver == "aside" && shareActiveThreadMcp == true)
    }

    /// What the host stores, as far as it says. Config values never leave the computer, so none are listed here.
    var instance: SettingsProviderJSONValue {
        var fields: [String: SettingsProviderJSONValue] = ["driver": .string(driver), "enabled": .bool(enabled)]
        if let displayName { fields["displayName"] = .string(displayName) }
        if let acpAgentId { fields["acpAgentId"] = .string(acpAgentId) }
        return .object(fields)
    }

    var auth: SettingsProviderAuthState {
        authFlow?.state ?? .init(instanceID: instanceId, phase: "idle", flowID: nil,
            authorizationURL: nil, message: nil, methods: nil, interaction: nil)
    }

    private nonisolated(unsafe) static let isoFormatter: ISO8601DateFormatter = ISO8601DateFormatter()
    private nonisolated(unsafe) static let isoFractionalFormatter: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return f
    }()

    func toUsageLimitAccount(machineLabel: String) -> UsageLimitAccount? {
        let wire: ProviderUsageWire? =
            (usage.flatMap { ($0.providerInstanceId == nil || $0.providerInstanceId == instanceId) ? $0 : nil })
            ?? (usageLimits.flatMap { ($0.providerInstanceId == nil || $0.providerInstanceId == instanceId) ? $0 : nil })
        guard let wire,
              let providerKind = LiveGoatCoreClient.mapUsageProviderKind(driver)
                ?? LiveGoatCoreClient.mapUsageProviderKind(instanceId) else { return nil }
        func parseDate(_ raw: String?) -> Date? {
            guard let s = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty else { return nil }
            return Self.isoFractionalFormatter.date(from: s) ?? Self.isoFormatter.date(from: s)
        }
        var seenWindowIDs: Set<String> = []
        let windows: [UsageLimitWindow] = (wire.windows ?? []).compactMap { w in
            let wid = w.id.trimmingCharacters(in: .whitespacesAndNewlines)
            let wlabel = w.label.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !wid.isEmpty, !wlabel.isEmpty, w.usedPercent.isFinite, seenWindowIDs.insert(wid).inserted else { return nil }
            return UsageLimitWindow(
                id: wid, label: wlabel, usedPercent: min(100, max(0, w.usedPercent)),
                resetsAt: parseDate(w.resetsAt), windowDurationMins: w.windowDurationMins,
                kind: w.kind, restoresPercent: w.restoresPercent, observedAt: parseDate(w.observedAt), exhausted: w.exhausted
            )
        }
        let isBlocked = windows.contains { $0.exhausted == true || $0.usedPercent >= 100 }
        let status: UsageLimitStatus = switch wire.status?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "ready", "ok", "available": isBlocked ? .blocked : .ready
        case "blocked", "exhausted", "limited": .blocked
        case "paused": .paused
        case "reauth", "unauthenticated", "auth_required": .reauth
        case "unavailable": .unknown
        default: probe.auth.status.lowercased() == "unauthenticated" ? .reauth : (!windows.isEmpty ? (isBlocked ? .blocked : .ready) : .unknown)
        }
        let accountID = wire.accountKey?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil ?? instanceId
        let name = SettingsProviderAccountsSelection.displayName(
            driver: driver, instanceID: instanceId, displayName: displayName, accountName: accountName, modelRoute: nil
        )
        let email = wire.accountLabel?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil
            ?? probe.auth.email?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil
        let resetCredits = wire.resetCredits.map { UsageResetCredits(availableCount: max(0, $0.availableCount), expiresIn: $0.expiresIn, canManage: false) }
        return UsageLimitAccount(
            id: accountID, provider: providerKind, name: name, email: email,
            plan: wire.plan?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil,
            status: status, releaseAt: parseDate(wire.releaseAt),
            note: wire.note?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil ?? wire.statusDetail?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmptyOrNil,
            windows: windows, resetCredits: resetCredits,
            signedInLabels: machineLabel.isEmpty ? [] : [machineLabel],
            sourceLabel: machineLabel.isEmpty ? nil : machineLabel,
            zeroSpendCap: wire.zeroSpendCap, checkedAt: parseDate(wire.checkedAt) ?? parseDate(probe.checkedAt)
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
    let accentAccounts: [ProviderAccentStore.Account]
    var environment: SettingsProviderEnvironment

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
                 scopes: Set<String>?, hostAllowsProviderAuth: Bool = false, hostAllowsProviderInstances: Bool = false,
                 accents: ProviderAccentStore = .shared) {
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
        let listed = Dictionary((root["providers"] as? [[String: Any]] ?? []).compactMap { entry in
            (entry["instanceId"] as? String).map { ($0, entry) }
        }, uniquingKeysWith: { first, _ in first })
        let accentAccounts = frame.providers.map {
            ProviderAccentStore.Account(instanceID: $0.instanceId, driver: $0.driver,
                                        hostAccent: ProviderAccentPalette.normalized(listed[$0.instanceId]?["accentColor"] as? String))
        }
        // Colours are read with the lock held, so a colour chosen meanwhile is never replaced by the one before it.
        lock.withLock {
            let colors = accents.accents(environmentID: environmentID, accounts: accentAccounts)
            let environment = SettingsProviderEnvironment(id: environmentID, label: label,
                canManageProviders: canManageOnPhone, canMutateProviderInstance: canManageOnPhone && hostAllowsProviderInstances,
                canRefreshProviders: true, canRemoveAuthMethod: false, supportsProviderInstancePreconditions: false,
                providerInstances: Dictionary(frame.providers.map { ($0.instanceId, $0.instance) }, uniquingKeysWith: { _, latest in latest }),
                providers: zip(frame.providers, accentAccounts).map { entry, account in
                    entry.account(canManageOnPhone: canManageOnPhone, accent: colors[entry.instanceId], hostAccent: account.hostAccent,
                                  configuredKeys: (listed[entry.instanceId]?["config"] as? [String]) ?? [])
                })
            snapshots[environmentID] = ProviderSnapshot(socketID: socketID, entries: frame.providers, accentAccounts: accentAccounts, environment: environment)
        }
        if let rawJSON = String(data: data, encoding: .utf8) {
            _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(
                environmentID: environmentID, section: .providerAccounts, payloadJSON: rawJSON
            )
        }
    }

    func clear(_ environmentID: String) {
        lock.withLock { snapshots[environmentID] = nil }
        _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(
            environmentID: environmentID, section: .providerAccounts, payloadJSON: #"{"providers":[]}"#
        )
    }

    /// Shows a colour changed on this phone without a new providers frame.
    func refreshAccents(_ environmentID: String, accents: ProviderAccentStore) {
        lock.withLock {
            guard var snapshot = snapshots[environmentID] else { return }
            let colors = accents.accents(environmentID: environmentID, accounts: snapshot.accentAccounts)
            for index in snapshot.environment.providers.indices {
                snapshot.environment.providers[index].accentColor = colors[snapshot.environment.providers[index].instanceID]
            }
            snapshots[environmentID] = snapshot
        }
    }

    fileprivate func snapshot(_ id: String) -> ProviderSnapshot? {
        lock.withLock { snapshots[id] }
    }

    func snapshotForTesting(_ id: String) -> SettingsProviderEnvironment? {
        snapshot(id)?.environment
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
            label: label, scopes: hello.scopes, hostAllowsProviderAuth: hostAllowsProviderAuth,
            hostAllowsProviderInstances: livePreview.hasCapability(providerInstancesCapability, for: environmentID),
            accents: catalog.accents)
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
        let expectedMutate = expectedManage && frames.livePreview.hasCapability(providerInstancesCapability, for: id)
        guard hello.phoneHelloReceived, hello.scopes?.contains("orchestration:read") == true,
              let value = frames.providerAccountsStore.snapshot(id), value.socketID == socket,
              value.environment.canManageProviders == expectedManage, value.environment.canMutateProviderInstance == expectedMutate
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
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Could not update provider sign-in."))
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
        let before = try providerSnapshot(environmentID)
        guard before.environment.canManageProviders, before.environment.canMutateProviderInstance else { throw providerAccountsDesktopOnly }
        let method: String, params: [String: Any]
        let clientRequestID: String
        let isApplied: (ProviderSnapshot) -> Bool
        switch mutation {
        case let .create(id, instance, requestID):
            clientRequestID = requestID
            let fields = Self.fields(instance)
            guard let driver = Self.text(fields["driver"]), ProviderAccountIdentity.supportsSeparateAccounts(driver) else { throw providerUnavailable }
            method = "set_provider_instance"
            var createParams = Self.instanceParams(id: id, driver: driver, enabled: true, acpAgentID: nil, fields: fields)
            createParams["createOnly"] = true
            params = createParams
            isApplied = { $0.entries.contains { $0.instanceId == id } }
        case let .upsert(id, instance, _):
            clientRequestID = UUID().uuidString
            // Everything the form does not show comes from the newest entry: the frame replaces the whole account.
            let entry = try before.entry(id), fields = Self.fields(instance), name = Self.text(fields["displayName"])
            guard Self.text(fields["driver"]) == entry.driver else { throw providerUnavailable }
            method = "set_provider_instance"
            params = Self.instanceParams(id: id, driver: entry.driver, enabled: entry.enabled, acpAgentID: entry.acpAgentId, fields: fields)
            isApplied = { snapshot in snapshot.entries.contains { $0.instanceId == id && $0.displayName == name } }
        case let .remove(id):
            clientRequestID = UUID().uuidString
            let entry = try before.entry(id)
            guard SettingsProviderAccountPlan.canRemove(instanceID: id, driver: entry.driver) else { throw defaultAccountStays }
            method = "delete_provider_instance"
            params = ["instanceId": id]
            isApplied = { !$0.entries.contains { $0.instanceId == id } }
        }
        if case .create = mutation {
            _ = try await performCanonicalRPCWithStructuredError(environmentID: environmentID, method: method,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: clientRequestID, expectedSocketID: before.socketID)
        } else {
            _ = try await performCanonicalRPC(environmentID: environmentID, method: method,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: clientRequestID, expectedSocketID: before.socketID)
        }
        if case let .remove(id) = mutation { frames.catalog.accents.forget(environmentID: environmentID, instanceID: id) }
        // The computer has made the change. A slow list or a lost connection must not look like a failure: the page watches both.
        for _ in 0..<50 {
            guard let current = try? providerSnapshot(environmentID) else { return before.environment }
            if isApplied(current) { return current.environment }
            guard (try? await Task.sleep(for: .milliseconds(100))) != nil else { break }
        }
        return (try? providerSnapshot(environmentID))?.environment ?? before.environment
    }

    public func setProviderAccountAccent(environmentID: String, instanceID: String, accentColor: String?) async throws {
        // The colour is the phone's own, so it is kept while the computer is out of reach too.
        guard lock.withLock({ pairedMachines[environmentID] != nil }) else { throw GoatCoreError.environmentOffline(environmentID: environmentID) }
        frames.catalog.accents.choose(accentColor, environmentID: environmentID, instanceID: instanceID)
        frames.providerAccountsStore.refreshAccents(environmentID, accents: frames.catalog.accents)
        frames.catalog.refreshProviderPresentation()
        notifyWorkspaceChanged()
    }

    private static func fields(_ value: SettingsProviderJSONValue) -> [String: SettingsProviderJSONValue] {
        if case let .object(fields) = value { fields } else { [:] }
    }
    private static func text(_ value: SettingsProviderJSONValue?) -> String? {
        if case let .string(text)? = value { ProviderAccountIdentity.trimmed(text) } else { nil }
    }
    /// `set_provider_instance` replaces the name and the switch, and merges `config` key by key. Only values the person typed are
    /// sent: a key is never cleared from here, because the phone cannot see whether the computer has one.
    private static func instanceParams(id: String, driver: String, enabled: Bool, acpAgentID: String?,
                                       fields: [String: SettingsProviderJSONValue]) -> [String: Any] {
        var params: [String: Any] = ["instanceId": id, "driver": driver, "enabled": enabled]
        params["displayName"] = text(fields["displayName"])
        params["acpAgentId"] = acpAgentID
        let config = self.fields(fields["config"] ?? .null).compactMapValues { text($0) }
        if !config.isEmpty { params["config"] = config }
        return params
    }
}
