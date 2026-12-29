import Foundation

/// Wire scope values accepted by Rust `POST /api/connectors/approvals/approve`
/// (`crates/goat2-contracts/src/connector.rs:735-747`).
public enum SettingsConnectorApprovalDecisionScope: String, Equatable, Sendable {
    case once = "once"
    case alwaysForThisBotReadOnly = "always_for_this_bot_read_only"
    case standingGrantExact = "standing_grant_exact"
}

/// A paired computer whose connectors Settings > Connectors can manage.
public struct SettingsConnectorComputer: Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let connected: Bool
    public init(id: String, label: String, connected: Bool) { self.id = id; self.label = label; self.connected = connected }
}

/// Connector calls to a named computer, so a change always reaches the one the page shows.
public protocol SettingsConnectorComputersServing: Sendable {
    /// Nil when this client does not tell computers apart (previews).
    func connectorComputers() async throws -> [SettingsConnectorComputer]?
    func loadConnectors(environmentID: String) async throws -> SettingsBotConnectorsSnapshot
    func setConnectorEnabled(environmentID: String, id: String, enabled: Bool) async throws
    func performConnectorAction(environmentID: String, _ action: SettingsConnectorAction) async throws -> URL?
}

public protocol SettingsConnectorDetailsServing: Sendable {
    func performSettingsConnectorDetailAction(_ action: SettingsConnectorDetailAction) async throws
    func performConnectorDetailAction(environmentID: String, _ action: SettingsConnectorDetailAction) async throws
}

extension LiveGoatCoreClient: SettingsConnectorComputersServing {
    public func connectorComputers() async throws -> [SettingsConnectorComputer]? {
        let state = botSettingsMachineSnapshot()
        return state.order.compactMap { id in
            state.records[id].map {
                SettingsConnectorComputer(id: id, label: botSettingsDisplayName(for: id, record: $0), connected: state.statuses[id] == .online)
            }
        }
    }
}

extension GoatCoreClientForwarding {
    private func connectorTarget(_ operation: String) async throws -> any SettingsConnectorComputersServing {
        guard let target = try await forwardingTarget(operation: operation) as? any SettingsConnectorComputersServing else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return target
    }

    public func connectorComputers() async throws -> [SettingsConnectorComputer]? {
        let target = try await forwardingTarget(operation: "loading connector computers")
        return try await (target as? any SettingsConnectorComputersServing)?.connectorComputers()
    }

    public func loadConnectors(environmentID: String) async throws -> SettingsBotConnectorsSnapshot {
        try await connectorTarget("loading connectors").loadConnectors(environmentID: environmentID)
    }

    public func setConnectorEnabled(environmentID: String, id: String, enabled: Bool) async throws {
        try await connectorTarget("updating connector").setConnectorEnabled(environmentID: environmentID, id: id, enabled: enabled)
    }

    public func performConnectorAction(environmentID: String, _ action: SettingsConnectorAction) async throws -> URL? {
        try await connectorTarget("managing connectors").performConnectorAction(environmentID: environmentID, action)
    }

    private func connectorDetailsTarget(_ operation: String) async throws -> any SettingsConnectorDetailsServing {
        guard let target = try await forwardingTarget(operation: operation) as? any SettingsConnectorDetailsServing else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return target
    }

    public func performConnectorDetailAction(environmentID: String, _ action: SettingsConnectorDetailAction) async throws {
        try await connectorDetailsTarget("managing connector details").performConnectorDetailAction(environmentID: environmentID, action)
    }

    public func performSettingsConnectorDetailAction(_ action: SettingsConnectorDetailAction) async throws {
        try await connectorDetailsTarget("managing connector details").performSettingsConnectorDetailAction(action)
    }
}

extension CutoverGatedGoatCoreClient: SettingsConnectorComputersServing {}
extension DeferredLiveGoatCoreClient: SettingsConnectorComputersServing {}
extension CutoverGatedGoatCoreClient: SettingsConnectorDetailsServing {}
extension DeferredLiveGoatCoreClient: SettingsConnectorDetailsServing {}

/// Live `GoatCoreBotSettingsCalling` bindings for Settings > Connectors over Pen HTTP
/// (`/api/connectors/*`) plus shared Noise-authenticated Pen HTTP helpers.
extension LiveGoatCoreClient: SettingsConnectorDetailsServing {
    func makePenHttpRequest(
        environmentID: String,
        method: String,
        path: String,
        headers: [String: String] = [:],
        bodyText: String? = nil,
        timeoutMs: UInt64 = 30_000
    ) throws -> PenHttpRequest {
        let machine = lock.withLock { pairedMachines[environmentID] }
        guard let machine else {
            throw GoatCoreError.environmentOffline(environmentID: botSettingsDisplayName(for: environmentID, record: nil))
        }
        let phoneIdentity = try LiveGoatCoreClientPairing.loadPhoneIdentity(for: machine, bridge: bridge, store: machineStore)
        let relays = LiveGoatCoreClientPairing.resolvedRelays(
            relays: machine.relays,
            direct: machine.direct,
            compiledRelays: bridge.compiledRelays()
        ).relays
        return PenHttpRequest(
            requestID: "pen-http-\(UUID().uuidString)",
            nodeID: machine.nodeID,
            remoteNoisePubB64: machine.remoteNoisePubB64,
            localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            relays: relays,
            direct: machine.direct,
            service: "goat2",
            method: method,
            path: path,
            headers: headers,
            bodyText: bodyText,
            timeoutMs: timeoutMs
        )
    }

    func performPenHttpJSON(
        environmentID: String,
        method: String,
        path: String,
        body: [String: Any]? = nil,
        timeoutMs: UInt64 = 30_000,
        toleratesMissingPath: Bool = false
    ) async throws -> [String: Any] {
        var headers = ["Accept": "application/json"]
        let bodyText: String?
        if let body {
            headers["Content-Type"] = "application/json"
            bodyText = LiveGoatCoreClientProjections.encodeJSON(body)
        } else {
            bodyText = nil
        }
        let request = try makePenHttpRequest(
            environmentID: environmentID,
            method: method,
            path: path,
            headers: headers,
            bodyText: bodyText,
            timeoutMs: timeoutMs
        )
        let response = try await bridge.penHttpRequest(request: request)
        let parsed = LiveGoatCoreClientProjections.parseJSONObject(response.body)
        guard (200..<300).contains(response.status) else {
            // An older computer has no such path and answers without an error code of its own.
            if toleratesMissingPath, [404, 405, 501].contains(Int(response.status)), parsed?["code"] == nil, parsed?["error"] == nil { return [:] }
            let nested = parsed?["error"] as? [String: Any]
            let msg = LiveGoatCoreClientBotSettingsStore.nonEmpty(nested?["message"])
                ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(parsed?["message"])
                ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(parsed?["error"])
                ?? "Request failed (\(response.status))."
            throw GoatCoreError.rpcFailure(message: msg)
        }
        return parsed ?? [:]
    }

    // MARK: - Connectors (`/api/connectors/*`)

    /// Matches RN `SettingsConnectorsRouteScreen.tsx:709-711`:
    /// `environments.find((env) => env.connection.phase === "connected") ?? environments[0] ?? null`.
    /// When `preferLoaded` is true (mutations against an already-loaded snapshot), stays pinned to
    /// `lastConnectorsEnvironmentID` even if it went offline so secrets/approvals fail closed instead
    /// of silently routing to a different computer.
    private func resolveBotSettingsConnectorsEnvironmentID(preferLoaded: Bool) -> String? {
        let state = botSettingsMachineSnapshot()
        if preferLoaded,
           let loaded = lock.withLock({ lastConnectorsEnvironmentID }),
           state.records[loaded] != nil {
            return loaded
        }
        if let online = state.order.first(where: { state.records[$0] != nil && state.statuses[$0] == .online }) {
            return online
        }
        return state.order.first(where: { state.records[$0] != nil })
    }

    public func loadBotSettingsConnectors() async throws -> SettingsBotConnectorsSnapshot {
        guard let envID = resolveBotSettingsConnectorsEnvironmentID(preferLoaded: false) else {
            return .noComputer
        }
        return try await loadConnectors(environmentID: envID)
    }

    public func loadConnectors(environmentID: String) async throws -> SettingsBotConnectorsSnapshot {
        let connectedEnv = try requireConnectedBotSettingsEnvironment(environmentID)
        let snapshotObj = try await performPenHttpJSON(
            environmentID: connectedEnv,
            method: "GET",
            path: "/api/connectors/snapshot"
        )
        let botsObj = try? await performPenHttpJSON(
            environmentID: connectedEnv,
            method: "GET",
            path: "/api/connectors/bots"
        )
        lock.withLock { lastConnectorsEnvironmentID = connectedEnv }
        let connectors = Self.parseConnectorSnapshot(snapshotObj)
        let rawBots = botsObj?["bots"] as? [[String: Any]]
        let bots = Self.parseConnectorBots(rawBots ?? [])
        let grants = Self.parseConnectorGrants(snapshotObj["standingGrants"] as? [[String: Any]] ?? [])
        let approvals = Self.parseConnectorApprovals(snapshotObj["pendingApprovals"] as? [[String: Any]] ?? [])
        let builtIns = Self.parseConnectorBuiltIns(snapshotObj["channels"] as? [[String: Any]] ?? [])
        return .detailed(
            connectors: connectors,
            bots: bots,
            grants: grants,
            approvals: approvals,
            builtIns: builtIns,
            catalog: Self.parseConnectorCatalog(snapshotObj, botsAreKnown: rawBots.map { $0.count == bots.count } ?? false)
        )
    }

    public func setBotSettingsConnectorEnabled(id: String, enabled: Bool) async throws {
        guard let envID = resolveBotSettingsConnectorsEnvironmentID(preferLoaded: true) else {
            throw GoatCoreError.rpcFailure(message: "No paired computer available.")
        }
        try await setConnectorEnabled(environmentID: envID, id: id, enabled: enabled)
    }

    public func setConnectorEnabled(environmentID: String, id: String, enabled: Bool) async throws {
        let connectedEnv = try requireConnectedBotSettingsEnvironment(environmentID)
        _ = try await performPenHttpJSON(
            environmentID: connectedEnv,
            method: "POST",
            path: "/api/connectors/update",
            body: ["connectorId": id, "enabled": enabled]
        )
    }

    public func performSettingsConnectorAction(_ action: SettingsConnectorAction) async throws -> URL? {
        guard let envID = resolveBotSettingsConnectorsEnvironmentID(preferLoaded: true) else {
            throw GoatCoreError.rpcFailure(message: "No paired computer available.")
        }
        return try await performConnectorAction(environmentID: envID, action)
    }

    public func performSettingsConnectorDetailAction(_ action: SettingsConnectorDetailAction) async throws {
        guard let envID = resolveBotSettingsConnectorsEnvironmentID(preferLoaded: true) else {
            throw GoatCoreError.rpcFailure(message: "No paired computer available.")
        }
        try await performConnectorDetailAction(environmentID: envID, action)
    }

    public func performConnectorDetailAction(environmentID: String, _ action: SettingsConnectorDetailAction) async throws {
        let connectedEnv = try requireConnectedBotSettingsEnvironment(environmentID)
        let request = Self.connectorDetailRequest(action)
        _ = try await performPenHttpJSON(environmentID: connectedEnv, method: "POST", path: request.path, body: request.body)
    }

    static func connectorDetailRequest(_ action: SettingsConnectorDetailAction) -> (path: String, body: [String: Any]) {
        switch action {
        case let .setToolTier(connectorID, toolName, tier):
            return (
                "/api/connectors/tool-tiers",
                ["connectorId": connectorID, "toolName": toolName, "tier": tier ?? NSNull()]
            )
        case let .setDefaultWriteTier(tier):
            return ("/api/connectors/default-write-tier", ["tier": tier ?? NSNull()])
        case let .revokeBotReadOnlyAllow(record):
            return (
                "/api/connectors/bot-readonly-allows/revoke",
                ["botId": record.botID, "connectorId": record.connectorID, "accountId": record.accountID, "toolName": record.toolName]
            )
        case let .updateConnector(connectorID, customInstructions, accountAction):
            var body: [String: Any] = ["connectorId": connectorID]
            if let customInstructions { body["customInstructions"] = customInstructions }
            if let accountAction {
                body["accountAction"] = switch accountAction {
                case let .addOrRename(accountID, label): ["action": "add_or_rename", "accountId": accountID, "label": label]
                case let .setDefault(accountID): ["action": "set_default", "accountId": accountID]
                case let .remove(accountID): ["action": "remove", "accountId": accountID]
                }
            }
            return ("/api/connectors/update", body)
        case let .completeOAuthCallback(callbackURL):
            return ("/api/connectors/oauth/complete", ["callbackUrl": callbackURL])
        }
    }

    public func performConnectorAction(environmentID: String, _ action: SettingsConnectorAction) async throws -> URL? {
        let connectedEnv = try requireConnectedBotSettingsEnvironment(environmentID)

        switch action {
        case let .reconsent(id, expectedSurfaceHash):
            _ = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/update",
                body: [
                    "connectorId": id,
                    "reconsent": true,
                    "expectedSurfaceHash": expectedSurfaceHash,
                ]
            )
            return nil

        case let .install(presetID):
            _ = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/install",
                body: ["presetId": presetID]
            )
            return nil

        case let .recordGoogleConsent(connectorID, fingerprint, consented):
            _ = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/google-ai-transfer/consent",
                body: ["connectorId": connectorID, "fingerprint": fingerprint, "consented": consented],
                toleratesMissingPath: true
            )
            return nil

        case let .attestPaidGeminiKey(providerInstanceID, fingerprint):
            _ = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/google-ai-transfer/paid-gemini-key",
                body: ["providerInstanceId": providerInstanceID, "fingerprint": fingerprint, "attested": true]
            )
            return nil

        case let .setBotAccess(botID, connectorID, access):
            _ = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/bot-scope",
                body: [
                    "botId": botID,
                    "connectorId": connectorID,
                    "access": access.rawValue,
                ]
            )
            return nil

        case let .decideApproval(id, hash, approve):
            try await decideConnectorApproval(environmentID: connectedEnv, id: id, hash: hash, approve: approve, scope: .once)
            return nil

        case let .approveAction(id, hash, scope):
            try await decideConnectorApproval(environmentID: connectedEnv, id: id, hash: hash, approve: true, scope: scope)
            return nil

        case let .revokeGrant(id):
            _ = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/standing-grants/revoke",
                body: ["grantId": id]
            )
            return nil

        case let .saveSecret(connectorID, slotName, value):
            // Secret values are write-only and must never be logged.
            _ = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/vault-secret",
                body: [
                    "connectorId": connectorID,
                    "slotName": slotName,
                    "value": value,
                ]
            )
            return nil

        case let .startOAuth(server, mobileScheme, accountID):
            var body: [String: Any] = ["server": server, "returnToMobileApp": true, "mobileScheme": mobileScheme]
            body["accountId"] = accountID
            let res = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/oauth/login",
                body: body
            )
            guard let rawURL = LiveGoatCoreClientBotSettingsStore.nonEmpty(res["authorizationUrl"]),
                  let url = Self.validatedStrictHttpsURL(rawURL) else {
                throw GoatCoreError.rpcFailure(message: "Invalid connector authorization URL.")
            }
            return url

        case let .completeOAuth(state, code):
            _ = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/oauth/complete",
                body: [
                    "state": state.trimmingCharacters(in: .whitespacesAndNewlines),
                    "code": code.trimmingCharacters(in: .whitespacesAndNewlines),
                ]
            )
            return nil

        case let .revokeOAuth(server):
            _ = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/oauth/revoke",
                body: ["server": server]
            )
            return nil
        }
    }

    public func decideBotSettingsConnectorApproval(
        id: String,
        hash: String,
        approve: Bool,
        scope: SettingsConnectorApprovalDecisionScope = .once
    ) async throws {
        guard let envID = resolveBotSettingsConnectorsEnvironmentID(preferLoaded: true) else {
            throw GoatCoreError.rpcFailure(message: "No paired computer available.")
        }
        try await decideConnectorApproval(environmentID: envID, id: id, hash: hash, approve: approve, scope: scope)
    }

    private func decideConnectorApproval(
        environmentID: String, id: String, hash: String, approve: Bool, scope: SettingsConnectorApprovalDecisionScope
    ) async throws {
        let connectedEnv = try requireConnectedBotSettingsEnvironment(environmentID)
        // Rust `validate_decision_scope` rejects non-`once` scopes when `approve == false`.
        let effectiveScope: SettingsConnectorApprovalDecisionScope = approve ? scope : .once
        _ = try await performPenHttpJSON(
            environmentID: connectedEnv,
            method: "POST",
            path: "/api/connectors/approvals/approve",
            body: [
                "approvalId": id,
                "approvalHash": hash,
                "approve": approve,
                "scope": effectiveScope.rawValue,
            ]
        )
    }

    public static func parseConnectorApprovalAllowedScopes(
        _ raw: [[String: Any]]
    ) -> [String: [SettingsConnectorApprovalDecisionScope]] {
        var result: [String: [SettingsConnectorApprovalDecisionScope]] = [:]
        for obj in raw {
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["approvalId"]) else { continue }
            let scopes = LiveGoatCoreClientBotSettingsStore.stringArray(obj["allowedScopes"])
                .compactMap(SettingsConnectorApprovalDecisionScope.init(rawValue:))
            result[id] = scopes.isEmpty ? [.once] : scopes
        }
        return result
    }

    /// GitHub is signed in to under Source Control, so it is no app to connect. An older computer still lists it.
    private static func isSourceControl(_ platform: String?) -> Bool { platform?.lowercased() == "github" }

    /// The apps the computer can connect. Every field but `id` may be missing: older computers send no topic, no
    /// recommendation and no install permission, and a missing permission means no.
    static func parseConnectorCatalog(_ snapshot: [String: Any], botsAreKnown: Bool = true) -> SettingsConnectorCatalog {
        typealias Store = LiveGoatCoreClientBotSettingsStore
        let entries = (snapshot["catalog"] as? [Any] ?? []).compactMap { item -> SettingsConnectorCatalogEntry? in
            guard let obj = item as? [String: Any], let id = Store.nonEmpty(obj["id"]) else { return nil }
            let channelPlatform = Store.nonEmpty(obj["channelPlatform"])
            guard !isSourceControl(channelPlatform) else { return nil }
            return SettingsConnectorCatalogEntry(
                id: id,
                displayName: Store.nonEmpty(obj["displayName"]) ?? id,
                summary: Store.nonEmpty(obj["description"]) ?? "",
                authMode: Store.nonEmpty(obj["authMode"]) ?? "",
                availability: Store.nonEmpty(obj["availability"]) ?? "ready",
                macOSOnly: (obj["macosOnly"] as? Bool) ?? false,
                oauthSupported: (obj["oauthSupported"] as? Bool) ?? false,
                channelPlatform: channelPlatform,
                topic: Store.nonEmpty(obj["topic"]),
                featured: (obj["featured"] as? Bool) ?? false,
                unavailableReason: Store.nonEmpty(obj["unavailableReason"]),
                managedOAuthClient: (obj["managedOauthClient"] as? Bool) ?? false
            )
        }
        let google = ConnectAppsGoogleRules(snapshot: snapshot)
        return SettingsConnectorCatalog(
            entries: entries,
            recommendedIDs: (snapshot["recommendedIds"] as? [Any] ?? []).compactMap { Store.nonEmpty($0) },
            phoneCanInstall: (snapshot["phoneCanInstallCatalog"] as? Bool) ?? false,
            reviewTools: (snapshot["reviewTools"] as? [String: Any] ?? [:]).compactMapValues { ($0 as? [Any])?.compactMap { Store.nonEmpty($0) } },
            ownClientIDs: Set((snapshot["ownClientIds"] as? [Any] ?? []).compactMap { Store.nonEmpty($0) }),
            aiTransfer: google.computer,
            aiTransferPerBot: google.perBot,
            aiTransferUnlistedBot: google.unlistedBot,
            aiTransferPerProvider: google.perProvider,
            botsAreKnown: botsAreKnown,
            googleDisconnectPurgeSupported: (snapshot["googleDisconnectPurgeSupported"] as? Bool) ?? false,
            botReadOnlyAllows: parseRootBotReadOnlyAllows(snapshot["botReadOnlyAllows"] as? [[String: Any]] ?? [])
        )
    }

    private static func parseRootBotReadOnlyAllows(_ raw: [[String: Any]]) -> [SettingsConnectorBotReadOnlyAllow] {
        raw.compactMap { obj in
            guard let connectorID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["connectorId"]),
                  let botID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["botId"]),
                  let accountID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["accountId"]),
                  let toolName = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["toolName"]) else { return nil }
            return SettingsConnectorBotReadOnlyAllow(botID: botID, connectorID: connectorID, accountID: accountID, toolName: toolName)
        }
    }

    static func parseConnectorSnapshot(_ snapshot: [String: Any]) -> [SettingsBotConnector] {
        let toolsByConnector = (snapshot["connectorTools"] as? [String: Any] ?? [:]).reduce(into: [String: [SettingsConnectorToolSummary]]()) { result, entry in
            result[entry.key] = parseConnectorTools(entry.value as? [[String: Any]] ?? [])
        }
        let tiersByConnector = parseConnectorToolTiers(snapshot["toolTiers"] as? [[String: Any]] ?? [])
        let allowsByConnector = parseBotReadOnlyAllows(snapshot["botReadOnlyAllows"] as? [[String: Any]] ?? [])
        let defaultWriteTier = LiveGoatCoreClientBotSettingsStore.nonEmpty(snapshot["defaultWriteTier"])
        return parseConnectors(
            snapshot["connectors"] as? [[String: Any]] ?? [],
            toolsByConnector: toolsByConnector,
            tiersByConnector: tiersByConnector,
            allowsByConnector: allowsByConnector,
            defaultWriteTier: defaultWriteTier
        )
    }

    private static func parseConnectors(
        _ raw: [[String: Any]],
        toolsByConnector: [String: [SettingsConnectorToolSummary]],
        tiersByConnector: [String: [SettingsConnectorToolTier]],
        allowsByConnector: [String: [SettingsConnectorBotReadOnlyAllow]],
        defaultWriteTier: String?
    ) -> [SettingsBotConnector] {
        raw.compactMap { obj in
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["id"]) else { return nil }
            let spec = obj["spec"] as? [String: Any]
            let oauthSupported = (spec?["oauth_supported"] as? Bool)
                ?? (spec?["oauthSupported"] as? Bool)
                ?? (obj["oauthSupported"] as? Bool)
                ?? false
            return SettingsBotConnector(
                id: id,
                displayName: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["displayName"]) ?? id,
                enabled: (obj["enabled"] as? Bool) ?? false,
                onboardingState: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["onboardingState"]) ?? "unknown",
                health: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["health"]) ?? "unknown",
                healthDetail: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["healthDetail"]),
                oauthSupported: oauthSupported,
                surfaceHash: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["surfaceHash"]),
                catalogPresetID: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["catalogPresetId"]),
                customInstructions: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["customInstructions"]),
                accounts: parseConnectorAccounts(obj["accounts"] as? [[String: Any]] ?? []),
                connectorTools: toolsByConnector[id] ?? [],
                toolTiers: tiersByConnector[id] ?? [],
                botReadOnlyAllows: allowsByConnector[id] ?? [],
                defaultWriteTier: defaultWriteTier
            )
        }
    }

    private static func parseConnectorAccounts(_ raw: [[String: Any]]) -> [SettingsConnectorAccount] {
        raw.compactMap { obj in
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["id"]) else { return nil }
            return SettingsConnectorAccount(
                id: id,
                label: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["label"]) ?? id,
                authKind: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["authKind"]) ?? "unknown",
                isDefault: (obj["isDefault"] as? Bool) ?? false,
                needsSignIn: (obj["needsSignIn"] as? Bool) ?? false,
                email: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["displayEmail"]) ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["email"])
            )
        }
    }

    private static func parseConnectorTools(_ raw: [[String: Any]]) -> [SettingsConnectorToolSummary] {
        raw.compactMap { obj in
            guard let toolName = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["toolName"]) else { return nil }
            return SettingsConnectorToolSummary(
                toolName: toolName,
                actionClass: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["actionClass"]) ?? "unknown"
            )
        }
    }

    private static func parseConnectorToolTiers(_ raw: [[String: Any]]) -> [String: [SettingsConnectorToolTier]] {
        raw.reduce(into: [String: [SettingsConnectorToolTier]]()) { result, obj in
            guard let connectorID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["connectorId"]),
                  let toolName = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["toolName"]),
                  let tier = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["tier"]) else { return }
            let updatedAtMs = (obj["updatedAtMs"] as? NSNumber)?.int64Value ?? 0
            result[connectorID, default: []].append(SettingsConnectorToolTier(toolName: toolName, tier: tier, updatedAtMs: updatedAtMs))
        }
    }

    private static func parseBotReadOnlyAllows(_ raw: [[String: Any]]) -> [String: [SettingsConnectorBotReadOnlyAllow]] {
        raw.reduce(into: [String: [SettingsConnectorBotReadOnlyAllow]]()) { result, obj in
            guard let connectorID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["connectorId"]),
                  let botID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["botId"]),
                  let accountID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["accountId"]),
                  let toolName = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["toolName"]) else { return }
            result[connectorID, default: []].append(SettingsConnectorBotReadOnlyAllow(botID: botID, connectorID: connectorID, accountID: accountID, toolName: toolName))
        }
    }

    private static func parseConnectorBots(_ raw: [[String: Any]]) -> [SettingsConnectorBot] {
        raw.compactMap { obj in
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["botId"]) else { return nil }
            let bindingsObj = obj["connectors"] as? [String: Any]
            // A bot without bindings is unrestricted; bindings without a default are Off (connectors_http.rs:545-550,
            // `BotConnectorBindings::default_access`).
            let defaultAccess: SettingsConnectorAccess = bindingsObj == nil ? .readWrite
                : (bindingsObj?["defaultAccess"] as? String).flatMap(SettingsConnectorAccess.init(rawValue:)) ?? .off
            var accessMap: [String: SettingsConnectorAccess] = [:]
            if let perConnector = bindingsObj?["connectors"] as? [String: Any] {
                for (connID, value) in perConnector {
                    if let entry = value as? [String: Any],
                       let accessStr = entry["access"] as? String,
                       let parsed = SettingsConnectorAccess(rawValue: accessStr) {
                        accessMap[connID] = parsed
                    }
                }
            }
            return SettingsConnectorBot(
                id: id,
                name: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["name"]) ?? id,
                defaultAccess: defaultAccess,
                connectorAccess: accessMap
            )
        }
    }

    private static func parseConnectorGrants(_ raw: [[String: Any]]) -> [SettingsConnectorGrant] {
        raw.compactMap { obj in
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["grantId"]) else { return nil }
            return SettingsConnectorGrant(
                id: id,
                accountID: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["accountId"]) ?? "",
                connectorID: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["connectorId"]) ?? "",
                action: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["action"]) ?? "",
                recipientOrTarget: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["recipientOrTarget"]) ?? "",
                createdAtMs: (obj["createdAtMs"] as? NSNumber)?.int64Value
            )
        }
    }

    static func parseConnectorBuiltIns(_ raw: [[String: Any]]) -> [SettingsConnectorBuiltIn] {
        raw.compactMap { obj in
            guard let platform = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["platform"]), !isSourceControl(platform) else { return nil }
            return SettingsConnectorBuiltIn(
                platform: platform,
                displayName: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["displayName"]) ?? platform.capitalized,
                connected: (obj["connected"] as? Bool) ?? false
            )
        }
    }

    private static func parseConnectorApprovals(_ raw: [[String: Any]]) -> [SettingsConnectorApproval] {
        let allowedScopes = parseConnectorApprovalAllowedScopes(raw)
        return raw.compactMap { obj in
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["approvalId"]),
                  let hash = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["approvalHash"]),
                  let connectorID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["connectorId"]),
                  let kind = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["kind"]) else {
                return nil
            }
            let origin: SettingsConnectorApprovalOrigin?
            if let o = obj["origin"] as? [String: Any],
               let threadID = LiveGoatCoreClientBotSettingsStore.nonEmpty(o["threadId"]) {
                origin = SettingsConnectorApprovalOrigin(
                    threadID: threadID,
                    parentThreadID: LiveGoatCoreClientBotSettingsStore.nonEmpty(o["parentThreadId"]),
                    botName: LiveGoatCoreClientBotSettingsStore.nonEmpty(o["botName"]),
                    role: LiveGoatCoreClientBotSettingsStore.nonEmpty(o["role"]),
                    depth: (o["depth"] as? NSNumber)?.intValue ?? 0
                )
            } else {
                origin = nil
            }

            let details: SettingsConnectorApproval.Details
            switch kind {
            case "install_preview":
                details = .install(
                    displayName: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["displayName"]) ?? connectorID,
                    serverURL: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["serverUrl"]),
                    command: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["command"]),
                    arguments: LiveGoatCoreClientBotSettingsStore.stringArray(obj["args"]),
                    allowedDomains: LiveGoatCoreClientBotSettingsStore.stringArray(obj["allowedDomains"]),
                    scopes: LiveGoatCoreClientBotSettingsStore.stringArray(obj["scopes"]),
                    readTools: LiveGoatCoreClientBotSettingsStore.stringArray(obj["readTools"]),
                    writeTools: LiveGoatCoreClientBotSettingsStore.stringArray(obj["writeTools"]),
                    externalSendTools: LiveGoatCoreClientBotSettingsStore.stringArray(obj["externalSendTools"])
                )
            case "draft_to_send":
                details = .draft(
                    from: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["fromLabel"]) ?? "",
                    to: LiveGoatCoreClientBotSettingsStore.stringArray(obj["to"]),
                    cc: LiveGoatCoreClientBotSettingsStore.stringArray(obj["cc"]),
                    bcc: LiveGoatCoreClientBotSettingsStore.stringArray(obj["bcc"]),
                    subject: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["subject"]) ?? "",
                    body: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["bodyPreview"]) ?? "",
                    attachmentNames: LiveGoatCoreClientBotSettingsStore.stringArray(obj["attachmentNames"])
                )
            case "external_action":
                let expiresAtMs = (obj["expiresAtMs"] as? NSNumber)?.doubleValue
                details = .externalAction(SettingsConnectorExternalAction(
                    toolName: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["toolName"]) ?? "Unknown tool",
                    accountID: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["accountId"]) ?? "",
                    target: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["recipientOrTarget"]),
                    actionClass: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["actionClass"]) ?? "",
                    reason: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["reason"]) ?? "",
                    argumentsPreview: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["argumentsPreview"]) ?? "",
                    allowedScopes: allowedScopes[id] ?? [.once],
                    expiresAt: expiresAtMs.map { Date(timeIntervalSince1970: $0 / 1000) }
                ))
            default:
                return nil
            }
            return SettingsConnectorApproval(
                id: id,
                hash: hash,
                connectorID: connectorID,
                origin: origin,
                details: details
            )
        }
    }
}
