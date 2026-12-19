import Foundation

/// Pure wire-frame parsers and OAuth/deep-link URL validators for `LiveGoatCoreClient`'s
/// Bot Channels (`bot_channel` + legacy `slack_channel`) bindings.
extension LiveGoatCoreClient {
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
            let msg = LiveGoatCoreClientBotSettingsStore.nonEmpty((res["ping"] as? [String: Any])?["message"]) ?? fallbackMessage
            return .message(msg)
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
            return SettingsBotChannelBinding(scopeID: scopeID, botID: botID)
        }
        let attachCap = obj["attachmentCapability"] as? [String: Any]
        return SettingsBotChannelConnection(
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
        let optObj = obj["toolOptIns"] as? [String: Any] ?? [:]
        let optIns = SettingsSlackToolOptIns(
            members: (optObj["members"] as? Bool) ?? false,
            history: (optObj["history"] as? Bool) ?? false,
            search: (optObj["search"] as? Bool) ?? false,
            historyChannelIDs: LiveGoatCoreClientBotSettingsStore.stringArray(optObj["historyChannelIds"])
        )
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
