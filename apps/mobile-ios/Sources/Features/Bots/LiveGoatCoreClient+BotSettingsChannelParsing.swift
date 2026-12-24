import Foundation

/// Pure wire-frame parsers and OAuth/deep-link URL validators for `LiveGoatCoreClient`'s
/// Bot Channels (`bot_channel` + legacy `slack_channel`) bindings.
extension LiveGoatCoreClient {
    static func listScopesRequest(
        platform: SettingsBotChannelPlatform,
        connectionID: String
    ) -> [String: Any] {
        [
            "op": "list_scopes",
            "platform": platform.rawValue,
            "connectionId": connectionID,
        ]
    }

    static func parseBotChannelScopes(_ response: [String: Any]) throws -> [SettingsBotChannelScopeOption] {
        guard (response["kind"] as? String) == "scopes" else {
            throw GoatCoreError.rpcFailure(message: "Unexpected bot_channel scopes response.")
        }
        return (response["scopes"] as? [[String: Any]] ?? []).compactMap { raw in
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(raw["id"]),
                  let name = LiveGoatCoreClientBotSettingsStore.nonEmpty(raw["name"]) else {
                return nil
            }
            return SettingsBotChannelScopeOption(
                id: id,
                name: name,
                isPrivate: (raw["isPrivate"] as? Bool) ?? false,
                isMember: (raw["isMember"] as? Bool) ?? false,
                kind: LiveGoatCoreClientBotSettingsStore.nonEmpty(raw["kind"])
            )
        }
    }

    static func updateRoutingRequest(
        platform: SettingsBotChannelPlatform,
        connectionID: String,
        bindings: [SettingsBotChannelBinding]
    ) -> [String: Any] {
        [
            "op": "update_routing",
            "platform": platform.rawValue,
            "connectionId": connectionID,
            "botBindings": bindings.map(bindingWire),
        ]
    }

    public func performBotChannelOperation(
        _ operation: SettingsBotChannelOperation
    ) async throws -> SettingsBotChannelOperationResult {
        let homeState = resolveBotSettingsHomeState()
        guard homeState.resolutionKnown else {
            throw GoatCoreError.rpcFailure(message: "GOAT Bot home is still loading. Try again.")
        }
        guard let envID = homeState.channelsTargetID else {
            throw GoatCoreError.rpcFailure(message: "No paired computer available.")
        }
        let connectedEnv = try requireWritableBotSettingsEnvironment(
            envID,
            message: "Permission required to manage channel settings."
        )

        switch operation {
        case let .startOAuth(platform, callbackOrigin):
            var req: [String: Any] = [
                "op": "start_oauth",
                "platform": platform.rawValue,
                "clientSurface": "mobile",
            ]
            if platform != .telegram,
               let origin = callbackOrigin?.trimmingCharacters(in: .whitespacesAndNewlines),
               !origin.isEmpty {
                req["callbackOrigin"] = origin
            }
            let res = try await callBotChannelRPC(environmentID: connectedEnv, request: req)
            guard (res["kind"] as? String) == "oauth_start",
                  let startObj = res["oauthStart"] as? [String: Any],
                  let urlStr = LiveGoatCoreClientBotSettingsStore.nonEmpty(startObj["authorizeUrl"]),
                  let url = Self.validatedBotChannelOAuthURL(urlStr, platform: platform),
                  let state = LiveGoatCoreClientBotSettingsStore.nonEmpty(startObj["state"]) else {
                throw GoatCoreError.rpcFailure(message: "Host did not return a valid OAuth onboarding URL.")
            }
            let handle = LiveGoatCoreClientBotSettingsStore.nonEmpty(startObj["deepLinkBotHandle"])
            if let stateRef = LiveGoatCoreClientBotSettingsStore.nonEmpty(startObj["stateRef"]) {
                return .oauthStartWithReference(url: url, state: state, stateRef: stateRef, botHandle: handle)
            }
            return .oauthStart(url: url, state: state, botHandle: handle)

        case let .completeOAuth(platform, state, handoffCode):
            let res = try await callBotChannelRPC(
                environmentID: connectedEnv,
                request: [
                    "op": "complete_oauth",
                    "platform": platform.rawValue,
                    "state": state,
                    "handoffCode": handoffCode,
                ]
            )
            return try Self.parseBotChannelOpResult(res, fallbackMessage: "Connected channel.")

        case let .configureByob(platform, connectionID, botToken, appToken, signingSecret):
            // Credentials are write-only; never log or persist them.
            var creds: [String: Any] = [
                "botToken": botToken,
                "clearCredentials": false,
            ]
            if let appToken, !appToken.isEmpty { creds["appToken"] = appToken }
            if let signingSecret, !signingSecret.isEmpty { creds["signingSecret"] = signingSecret }
            var req: [String: Any] = [
                "op": "configure_byob",
                "platform": platform.rawValue,
                "enabled": true,
                "credentials": creds,
            ]
            if let connectionID, !connectionID.isEmpty { req["connectionId"] = connectionID }
            let res = try await callBotChannelRPC(environmentID: connectedEnv, request: req)
            return try Self.parseBotChannelOpResult(res, fallbackMessage: "Channel settings saved.")

        case let .updateRouting(platform, connectionID, bindings):
            let res = try await callBotChannelRPC(
                environmentID: connectedEnv,
                request: Self.updateRoutingRequest(platform: platform, connectionID: connectionID, bindings: bindings)
            )
            return try Self.parseBotChannelOpResult(res, fallbackMessage: "Channel routing saved.")

        case let .setScope(platform, connectionID, scope):
            let res = try await callBotChannelRPC(
                environmentID: connectedEnv,
                request: [
                    "op": "update_routing",
                    "platform": platform.rawValue,
                    "connectionId": connectionID,
                    "channelScope": scope.isListed ? "listed" : "all",
                    "allowedScopeIds": scope.channelIDs,
                ]
            )
            return try Self.parseBotChannelOpResult(res, fallbackMessage: "Channel settings saved.")

        case let .setToolOptIns(connectionID, teamID, expected, toolOptIns):
            _ = try await callLegacySlackRPC(
                environmentID: connectedEnv,
                request: [
                    "op": "set_tool_opt_ins", "connectionId": connectionID, "teamId": teamID,
                    "expectedToolOptIns": Self.toolOptInsWire(expected), "toolOptIns": Self.toolOptInsWire(toolOptIns),
                ]
            )
            return .message("Agent tools saved.")

        case let .testPing(platform, connectionID):
            let res = try await callBotChannelRPC(
                environmentID: connectedEnv,
                request: ["op": "test_ping", "platform": platform.rawValue, "connectionId": connectionID]
            )
            return try Self.parseBotChannelOpResult(res, fallbackMessage: "Connection check completed.")

        case let .reconnect(platform, connectionID):
            let res = try await callBotChannelRPC(
                environmentID: connectedEnv,
                request: ["op": "reconnect", "platform": platform.rawValue, "connectionId": connectionID]
            )
            return try Self.parseBotChannelOpResult(res, fallbackMessage: "Reconnecting channel.")

        case let .issueLinkCode(platform, connectionID):
            let res = try await callBotChannelRPC(
                environmentID: connectedEnv,
                request: ["op": "issue_link_code", "platform": platform.rawValue, "connectionId": connectionID]
            )
            return try Self.parseBotChannelOpResult(res, fallbackMessage: "Issued link code.")

        case let .unlinkUser(platform, connectionID, externalUserID):
            let res = try await callBotChannelRPC(
                environmentID: connectedEnv,
                request: [
                    "op": "unlink_user",
                    "platform": platform.rawValue,
                    "connectionId": connectionID,
                    "externalUserId": externalUserID,
                ]
            )
            return try Self.parseBotChannelOpResult(res, fallbackMessage: "Unlinked account.")

        case let .legacyTestPing(connectionID):
            let res = try await callLegacySlackRPC(environmentID: connectedEnv, request: ["op": "test_ping", "connectionId": connectionID])
            return Self.parsePing(res, fallbackMessage: "Connection check completed.")

        case let .legacyReconnect(connectionID):
            _ = try await callLegacySlackRPC(environmentID: connectedEnv, request: ["op": "reconnect", "connectionId": connectionID])
            return .message("Reconnecting Slack.")

        case let .legacyIssueLinkCode(connectionID):
            let res = try await callLegacySlackRPC(environmentID: connectedEnv, request: ["op": "issue_link_code", "connectionId": connectionID])
            guard let linkObj = res["linkCode"] as? [String: Any],
                  let code = LiveGoatCoreClientBotSettingsStore.nonEmpty(linkObj["code"]),
                  let expiresAt = LiveGoatCoreClientBotSettingsStore.nonEmpty(linkObj["expiresAt"]) else {
                throw GoatCoreError.rpcFailure(message: "Missing Slack link code response.")
            }
            return .linkCode(code: code, expiresAt: expiresAt, deepLinkURL: nil)

        case let .legacyUnlinkUser(connectionID, slackUserID):
            _ = try await callLegacySlackRPC(
                environmentID: connectedEnv,
                request: ["op": "unlink_user", "connectionId": connectionID, "slackUserId": slackUserID]
            )
            return .message("Unlinked Slack user.")

        case let .legacySetToolOptIns(connectionID, toolOptIns):
            _ = try await callLegacySlackRPC(
                environmentID: connectedEnv,
                request: [
                    "op": "set_tool_opt_ins",
                    "connectionId": connectionID,
                    "toolOptIns": Self.toolOptInsWire(toolOptIns),
                ]
            )
            return .message("Agent tools saved.")
        }
    }

    static func bindingWire(_ binding: SettingsBotChannelBinding) -> [String: Any] {
        var wire: [String: Any] = ["scopeId": binding.scopeID, "botId": binding.botID]
        if let label = binding.label { wire["label"] = label }
        return wire
    }

    static func toolOptInsWire(_ options: SettingsSlackToolOptIns) -> [String: Any] {
        [
            "members": options.members, "history": options.history,
            "historyChannelIds": options.historyChannelIDs, "search": options.search,
        ]
    }

    private static func parseToolOptIns(_ obj: [String: Any]) -> SettingsSlackToolOptIns {
        SettingsSlackToolOptIns(
            members: (obj["members"] as? Bool) ?? false,
            history: (obj["history"] as? Bool) ?? false,
            search: (obj["search"] as? Bool) ?? false,
            historyChannelIDs: LiveGoatCoreClientBotSettingsStore.stringArray(obj["historyChannelIds"])
        )
    }

    /// A ping can come back refused: ok says so, and only an answered one reads as a success (buildPingFeedback,
    /// MobileBotChannelsParts.tsx).
    private static func parsePing(_ res: [String: Any], fallbackMessage: String) -> SettingsBotChannelOperationResult {
        let ping = res["ping"] as? [String: Any]
        let message = LiveGoatCoreClientBotSettingsStore.nonEmpty(ping?["message"])
        let connection = (res["connection"] as? [String: Any]).flatMap { parseBotChannelConnection($0, linkedUsersRaw: nil) }
        let isAnswered = (ping?["ok"] as? Bool) ?? true
        if isAnswered, connection == nil { return .message(message ?? fallbackMessage) }
        return .ping(ok: isAnswered, message: isAnswered ? message ?? fallbackMessage : message, connection: connection)
    }

    func callBotChannelRPC(environmentID: String, request: [String: Any]) async throws -> [String: Any] {
        let raw = try await performCanonicalRPC(
            environmentID: environmentID,
            method: "bot_channel",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": request]),
            clientRequestID: UUID().uuidString
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let botChannel = root["botChannel"] as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: "Malformed bot_channel response.")
        }
        return botChannel
    }

    func callLegacySlackRPC(environmentID: String, request: [String: Any]) async throws -> [String: Any] {
        let raw = try await performCanonicalRPC(
            environmentID: environmentID,
            method: "slack_channel",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["request": request]),
            clientRequestID: UUID().uuidString
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let slackChannel = root["slackChannel"] as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: "Malformed slack_channel response.")
        }
        return slackChannel
    }

    static func parseBotChannelOpResult(
        _ res: [String: Any],
        fallbackMessage: String
    ) throws -> SettingsBotChannelOperationResult {
        switch res["kind"] as? String {
        case "connection":
            if let connObj = res["connection"] as? [String: Any],
               let conn = parseBotChannelConnection(connObj, linkedUsersRaw: res["linkedUsers"] as? [[String: Any]]) {
                return .connection(conn)
            }
            return .message(fallbackMessage)
        case "ping":
            return parsePing(res, fallbackMessage: fallbackMessage)
        case "link_code":
            guard let linkObj = res["linkCode"] as? [String: Any],
                  let code = LiveGoatCoreClientBotSettingsStore.nonEmpty(linkObj["code"]),
                  let expiresAt = LiveGoatCoreClientBotSettingsStore.nonEmpty(linkObj["expiresAt"]) else {
                throw GoatCoreError.rpcFailure(message: "Missing channel link code.")
            }
            let deepLink = LiveGoatCoreClientBotSettingsStore.nonEmpty(linkObj["deepLinkUrl"])
                .flatMap(Self.validatedTelegramDeepLinkURL)
            return .linkCode(code: code, expiresAt: expiresAt, deepLinkURL: deepLink)
        default:
            return .message(fallbackMessage)
        }
    }

    static func validatedBotChannelOAuthURL(_ raw: String, platform: SettingsBotChannelPlatform) -> URL? {
        if platform == .telegram {
            return validatedTelegramDeepLinkURL(raw)
        }
        return validatedStrictHttpsURL(raw)
    }

    static func validatedStrictHttpsURL(_ raw: String) -> URL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let comps = URLComponents(string: trimmed),
              comps.scheme?.lowercased() == "https",
              let host = comps.host, !host.isEmpty,
              comps.user == nil,
              comps.password == nil else {
            return nil
        }
        return comps.url
    }

    static func validatedTelegramDeepLinkURL(_ raw: String) -> URL? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let comps = URLComponents(string: trimmed),
              comps.user == nil,
              comps.password == nil else {
            return nil
        }
        let scheme = comps.scheme?.lowercased()
        if scheme == "tg" {
            return comps.url
        }
        if scheme == "https", let host = comps.host?.lowercased(), host == "t.me" || host == "telegram.me" {
            return comps.url
        }
        return nil
    }

    static func parseBotChannelConnection(
        _ obj: [String: Any],
        linkedUsersRaw: [[String: Any]]?
    ) -> SettingsBotChannelConnection? {
        guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["connectionId"]),
              let platformRaw = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["platform"]),
              let platform = SettingsBotChannelPlatform(rawValue: platformRaw) else {
            return nil
        }
        let name = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["displayName"])
            ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["botHandle"])
            ?? LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["externalScopeId"])
            ?? platform.label
        let status = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["status"]) ?? "disabled"
        let users: [SettingsBotChannelLinkedUser] = (linkedUsersRaw ?? []).compactMap { user in
            guard let userID = LiveGoatCoreClientBotSettingsStore.nonEmpty(user["externalUserId"]) else { return nil }
            return SettingsBotChannelLinkedUser(
                id: userID,
                displayName: LiveGoatCoreClientBotSettingsStore.nonEmpty(user["displayName"]),
                goatAccountID: LiveGoatCoreClientBotSettingsStore.nonEmpty(user["goatAccountId"]) ?? ""
            )
        }
        let bindings: [SettingsBotChannelBinding] = (obj["botBindings"] as? [[String: Any]] ?? []).compactMap { b in
            guard let scopeID = LiveGoatCoreClientBotSettingsStore.nonEmpty(b["scopeId"]),
                  let botID = LiveGoatCoreClientBotSettingsStore.nonEmpty(b["botId"]) else {
                return nil
            }
            return SettingsBotChannelBinding(scopeID: scopeID, botID: botID, label: LiveGoatCoreClientBotSettingsStore.nonEmpty(b["label"]))
        }
        let attachCap = obj["attachmentCapability"] as? [String: Any]
        var connection = SettingsBotChannelConnection(
            id: id,
            platform: platform,
            name: name,
            status: status,
            linkedUsers: users,
            mode: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["mode"]),
            externalScopeID: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["externalScopeId"]),
            authMode: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["authMode"]),
            runtimeMode: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["unlinkedRuntimeModeCeiling"]),
            inboundDirect: attachCap?["inboundDirect"] as? Bool,
            outboundDirect: attachCap?["outboundDirect"] as? Bool,
            attachmentNote: LiveGoatCoreClientBotSettingsStore.nonEmpty(attachCap?["note"]),
            lastError: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["lastError"]),
            remoteRevokeWarning: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["remoteRevokeWarning"]),
            bindings: bindings,
            scopeReport: parseScopeReport(obj["scopeReport"] as? [String: Any])
        )
        connection.channelScope = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["channelScope"]).map {
            SettingsBotChannelScope(
                isListed: $0 == "listed", channelIDs: LiveGoatCoreClientBotSettingsStore.stringArray(obj["allowedScopeIds"])
            )
        }
        connection.toolOptIns = (obj["slackToolOptIns"] as? [String: Any]).map(parseToolOptIns)
        connection.hasUserToken = obj["hasUserToken"] as? Bool
        return connection
    }

    static func parseLegacySlackConfig(
        _ obj: [String: Any],
        linkedUsersRaw: [[String: Any]]?
    ) -> SettingsLegacySlackConfiguration? {
        guard let connID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["connectionId"]) else { return nil }
        let users: [SettingsBotChannelLinkedUser] = (linkedUsersRaw ?? []).compactMap { user in
            guard let uid = LiveGoatCoreClientBotSettingsStore.nonEmpty(user["slackUserId"]) else { return nil }
            return SettingsBotChannelLinkedUser(
                id: uid,
                displayName: nil,
                goatAccountID: LiveGoatCoreClientBotSettingsStore.nonEmpty(user["goatAccountId"]) ?? ""
            )
        }
        let optIns = parseToolOptIns(obj["toolOptIns"] as? [String: Any] ?? [:])
        return SettingsLegacySlackConfiguration(
            connectionID: connID,
            hasAppToken: (obj["hasAppToken"] as? Bool) ?? false,
            hasBotToken: (obj["hasBotToken"] as? Bool) ?? false,
            status: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["status"]) ?? "disabled",
            teamID: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["teamId"]),
            botUserID: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["botUserId"]),
            authMode: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["authMode"]) ?? "linked",
            runtimeMode: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["unlinkedRuntimeModeCeiling"]) ?? "approval-required",
            linkedUsers: users,
            toolOptIns: optIns,
            hasUserToken: obj["hasUserToken"] as? Bool,
            scopeReport: parseScopeReport(obj["scopeReport"] as? [String: Any]),
            lastError: LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["lastError"])
        )
    }

    private static func parseScopeReport(_ obj: [String: Any]?) -> SettingsSlackScopeReport? {
        guard let obj else { return nil }
        return SettingsSlackScopeReport(
            granted: (obj["granted"] as? [Any])?.compactMap { $0 as? String },
            missingRequired: LiveGoatCoreClientBotSettingsStore.stringArray(obj["missingRequired"]),
            missingFeature: LiveGoatCoreClientBotSettingsStore.stringArray(obj["missingFeature"])
        )
    }
}
