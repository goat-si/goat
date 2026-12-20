import Foundation

/// Wire scope values accepted by Rust `POST /api/connectors/approvals/approve`
/// (`crates/goat2-contracts/src/connector.rs:735-747`).
public enum SettingsConnectorApprovalDecisionScope: String, Equatable, Sendable {
    case once = "once"
    case alwaysForThisBotReadOnly = "always_for_this_bot_read_only"
    case standingGrantExact = "standing_grant_exact"
}

/// Live `GoatCoreBotSettingsCalling` bindings for Settings > Connectors over Pen HTTP
/// (`/api/connectors/*`) plus shared Noise-authenticated Pen HTTP helpers.
extension LiveGoatCoreClient {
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
        timeoutMs: UInt64 = 30_000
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
        let connectedEnv = try requireConnectedBotSettingsEnvironment(envID)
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
        let connectors = Self.parseConnectors(snapshotObj["connectors"] as? [[String: Any]] ?? [])
        let bots = Self.parseConnectorBots(botsObj?["bots"] as? [[String: Any]] ?? [])
        let grants = Self.parseConnectorGrants(snapshotObj["standingGrants"] as? [[String: Any]] ?? [])
        let approvals = Self.parseConnectorApprovals(snapshotObj["pendingApprovals"] as? [[String: Any]] ?? [])
        let builtIns = Self.parseConnectorBuiltIns(snapshotObj["channels"] as? [[String: Any]] ?? [])
        return .detailed(
            connectors: connectors,
            bots: bots,
            grants: grants,
            approvals: approvals,
            builtIns: builtIns
        )
    }

    public func setBotSettingsConnectorEnabled(id: String, enabled: Bool) async throws {
        guard let envID = resolveBotSettingsConnectorsEnvironmentID(preferLoaded: true) else {
            throw GoatCoreError.rpcFailure(message: "No paired computer available.")
        }
        let connectedEnv = try requireConnectedBotSettingsEnvironment(envID)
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
        let connectedEnv = try requireConnectedBotSettingsEnvironment(envID)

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
            try await decideBotSettingsConnectorApproval(id: id, hash: hash, approve: approve, scope: .once)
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

        case let .startOAuth(server, mobileScheme):
            let res = try await performPenHttpJSON(
                environmentID: connectedEnv,
                method: "POST",
                path: "/api/connectors/oauth/login",
                body: [
                    "server": server,
                    "returnToMobileApp": true,
                    "mobileScheme": mobileScheme,
                ]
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
        let connectedEnv = try requireConnectedBotSettingsEnvironment(envID)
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

    private static func parseConnectors(_ raw: [[String: Any]]) -> [SettingsBotConnector] {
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
                catalogPresetID: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["catalogPresetId"])
            )
        }
    }

    private static func parseConnectorBots(_ raw: [[String: Any]]) -> [SettingsConnectorBot] {
        raw.compactMap { obj in
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["botId"]) else { return nil }
            let bindingsObj = obj["connectors"] as? [String: Any]
            let defaultAccess = (bindingsObj?["defaultAccess"] as? String)
                .flatMap(SettingsConnectorAccess.init(rawValue:)) ?? .off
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
                recipientOrTarget: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["recipientOrTarget"]) ?? ""
            )
        }
    }

    private static func parseConnectorBuiltIns(_ raw: [[String: Any]]) -> [SettingsConnectorBuiltIn] {
        raw.compactMap { obj in
            guard let platform = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["platform"]) else { return nil }
            return SettingsConnectorBuiltIn(
                platform: platform,
                displayName: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["displayName"]) ?? platform.capitalized,
                connected: (obj["connected"] as? Bool) ?? false
            )
        }
    }

    private static func parseConnectorApprovals(_ raw: [[String: Any]]) -> [SettingsConnectorApproval] {
        raw.compactMap { obj in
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
                let accountID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["accountId"])
                let botID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["botId"])
                let recipientOrTarget = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["recipientOrTarget"])
                let toolName = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["toolName"]) ?? "External action"
                let actionClass = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["actionClass"])
                let argumentsPreview = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["argumentsPreview"])
                let reason = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["reason"])
                let subject: String = {
                    guard let actionClass else { return toolName }
                    let label = actionClass.replacingOccurrences(of: "_", with: " ")
                    return "\(toolName) (\(label))"
                }()
                let body = argumentsPreview ?? reason ?? ""
                details = .draft(
                    from: accountID ?? botID ?? connectorID,
                    to: recipientOrTarget.map { [$0] } ?? [connectorID],
                    cc: [],
                    bcc: [],
                    subject: subject,
                    body: body,
                    attachmentNames: []
                )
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
