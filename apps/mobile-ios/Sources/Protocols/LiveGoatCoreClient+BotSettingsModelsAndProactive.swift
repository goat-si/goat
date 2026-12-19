import Foundation

/// Live `GoatCoreBotSettingsCalling` bindings for Bot Models/Fallbacks (`list_bots`, `update_bot`)
/// and Proactive Bot (`proactive_action`, `update_settings.proactiveBot`).
extension LiveGoatCoreClient {
    private static let allowedProactiveSourceKinds: Set<String> = [
        "threads", "github", "slack", "discord",
    ]

    // MARK: - Bot Models & Fallbacks

    public func loadSettingsBotModels(environmentID: String) async throws -> SettingsBotModelsSnapshot {
        let envID = try requireConnectedBotSettingsEnvironment(environmentID)
        let rawBots = try await fetchRawBotProfiles(environmentID: envID)
        let mainBot = rawBots.first(where: { ($0["role"] as? String)?.lowercased() == "main" }) ?? rawBots.first
        guard let mainBot,
              let botID = LiveGoatCoreClientBotSettingsStore.nonEmpty(mainBot["botId"]) else {
            GoatCoreLog.warning("BotSettings loadSettingsBotModels failed env=\(envID) reason=no_main_bot_profile rawCount=\(rawBots.count)")
            throw GoatCoreError.rpcFailure(message: "No GOAT Bot profile found on this computer.")
        }
        let envSnap = frames.botSettings.snapshot(for: envID)
        var choices = envSnap.modelChoices

        let selectedObj = mainBot["defaultModelSelection"] as? [String: Any]
        let selected = Self.parseModelChoice(selectedObj, catalog: choices)
            ?? choices.first
            ?? SettingsBotModelChoice(instanceID: "codex", model: "default", label: "Default", providerLabel: "Codex")
        if !choices.contains(where: { $0.id == selected.id }) {
            choices.insert(selected, at: 0)
        }

        let rawFallbacks = mainBot["approvedFallbacks"] as? [[String: Any]] ?? []
        let fallbacks: [SettingsBotFallback] = rawFallbacks.compactMap { entry in
            guard let sel = Self.parseModelChoice(entry["selection"] as? [String: Any], catalog: choices) else {
                return nil
            }
            let consent = Self.parseFallbackConsent(entry["consent"] as? [String: Any], catalog: choices)
            return SettingsBotFallback(selection: sel, consent: consent)
        }

        let connected = botSettingsMachineSnapshot().statuses[envID] == .online
        let latestSnap = frames.botSettings.snapshot(for: envID)
        return SettingsBotModelsSnapshot(
            environmentID: envID,
            botID: botID,
            connected: connected,
            writable: latestSnap.canOperate(connected: connected),
            selected: selected,
            choices: choices,
            backupsSupported: latestSnap.supportsBotModelPolicy,
            fallbacks: fallbacks,
            sessionRouting: nil,
            autoPlacement: nil,
            settingsWritable: latestSnap.canWriteSettings(connected: connected)
        )
    }

    public func setSettingsBotModel(
        environmentID: String,
        botID: String,
        selection: SettingsBotModelChoice
    ) async throws {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to change bot model."
        )
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "botId": botID,
                "defaultModelSelection": Self.encodeModelSelection(selection),
            ]),
            clientRequestID: UUID().uuidString
        )
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
           let botObj = root["bot"] as? [String: Any] {
            frames.botSettings.upsertBotProfileObject(environmentID: envID, botObject: botObj)
        }
    }

    public func setSettingsBotFallbacks(
        environmentID: String,
        botID: String,
        fallbacks: [SettingsBotFallback]
    ) async throws {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to update backup bot models."
        )
        let envSnap = frames.botSettings.snapshot(for: envID)
        if envSnap.hostStatusReceived && !envSnap.supportsBotModelPolicy {
            throw GoatCoreError.rpcFailure(message: "This host does not support backup bot models.")
        }
        let wireFallbacks: [[String: Any]] = fallbacks.map { fallback in
            var entry: [String: Any] = ["selection": Self.encodeModelSelection(fallback.selection)]
            if let consent = fallback.consent {
                entry["consent"] = [
                    "fromProvider": consent.fromProvider,
                    "selection": Self.encodeModelSelection(consent.selection),
                    "consentedAt": Self.formatRFC3339(consent.consentedAt),
                    "scope": consent.scope,
                ]
            }
            return entry
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "botId": botID,
                "approvedFallbacks": wireFallbacks,
            ]),
            clientRequestID: UUID().uuidString
        )
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
           let botObj = root["bot"] as? [String: Any] {
            frames.botSettings.upsertBotProfileObject(environmentID: envID, botObject: botObj)
        }
    }

    public func setSettingsBotRouting(environmentID: String, update: SettingsBotRoutingUpdate) async throws {
        _ = try requireWritableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to change bot routing settings."
        )
        // GOAT 2 closed `update_settings` schema does not define v1 `goatBotSessionRouting` / `channelAutoPlacement`.
        throw GoatCoreError.rpcFailure(message: "This host does not support legacy bot routing settings.")
    }

    // MARK: - Proactive Bot (`proactive_action` + `update_settings.proactiveBot`)

    public func loadSettingsBotProactive(environmentID: String) async throws -> SettingsBotProactiveSnapshot {
        let state = botSettingsMachineSnapshot()
        guard let rec = state.records[environmentID] else {
            throw GoatCoreError.environmentOffline(environmentID: botSettingsDisplayName(for: environmentID, record: nil))
        }
        let connected = state.statuses[environmentID] == .online
        let computer = botSettingsDisplayName(for: environmentID, record: rec)
        let envSnap = frames.botSettings.snapshot(for: environmentID)
        let settings = envSnap.proactiveSettings ?? LiveGoatCoreClientBotSettingsStore.defaultProactiveSettings()
        var discordConfigured = envSnap.proactiveDiscordConfigured ?? false
        var audit: [SettingsBotProactiveAudit] = []

        if connected {
            if let statusRes = try? await callProactiveRPC(environmentID: environmentID, action: ["action": "get_status"]),
               let statusObj = statusRes["status"] as? [String: Any],
               let configured = statusObj["discordTokenConfigured"] as? Bool {
                discordConfigured = configured
                frames.botSettings.updateLocalProactiveDiscordToken(environmentID: environmentID, configured: configured)
            }
            if let auditRes = try? await callProactiveRPC(
                environmentID: environmentID,
                action: ["action": "list_audit", "limit": 25]
            ),
               let rawAudit = auditRes["audit"] as? [[String: Any]] {
                audit = rawAudit.compactMap { entry in
                    guard let id = (entry["id"] as? NSNumber)?.intValue else { return nil }
                    return SettingsBotProactiveAudit(
                        id: id,
                        outcome: LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["outcome"]) ?? "unknown",
                        tokenCost: (entry["tokenCostEst"] as? NSNumber)?.intValue ?? 0,
                        detail: (entry["detail"] as? String) ?? ""
                    )
                }
            }
        }

        let finalConnected = botSettingsMachineSnapshot().statuses[environmentID] == .online
        let latestSnap = frames.botSettings.snapshot(for: environmentID)
        return SettingsBotProactiveSnapshot(
            environmentID: environmentID,
            computer: computer,
            connected: finalConnected,
            canWrite: latestSnap.canWriteSettings(connected: finalConnected),
            canOperate: latestSnap.canOperate(connected: finalConnected),
            discordTokenConfigured: discordConfigured,
            settings: settings,
            audit: audit
        )
    }

    public func saveSettingsBotProactive(
        environmentID: String,
        settings: SettingsBotProactiveSettings
    ) async throws {
        let envID = try requireWritableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to save proactive settings."
        )
        _ = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_settings",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "proactiveBot": LiveGoatCoreClientBotSettingsStore.encodeProactiveSettings(settings),
            ]),
            clientRequestID: UUID().uuidString
        )
        frames.botSettings.updateLocalProactiveSettings(environmentID: envID, settings: settings)
    }

    public func runSettingsBotProactive(environmentID: String) async throws -> String {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to run Proactive Bot."
        )
        let res = try await callProactiveRPC(
            environmentID: envID,
            action: ["action": "run_now", "forceIncludeRecent": false]
        )
        if let msg = LiveGoatCoreClientBotSettingsStore.nonEmpty(res["message"]) {
            return msg
        }
        if let outcome = LiveGoatCoreClientBotSettingsStore.nonEmpty(res["runOutcome"]) {
            return outcome.replacingOccurrences(of: "_", with: " ").capitalized
        }
        return "Proactive run completed."
    }

    public func setSettingsBotProactiveDiscordToken(environmentID: String, token: String?) async throws {
        let envID = try requireWritableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to update Discord token."
        )
        // Token is write-only; never log it.
        var action: [String: Any] = ["action": "update_discord_token"]
        let trimmed = token?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmed.isEmpty {
            action["token"] = trimmed
        }
        _ = try await callProactiveRPC(environmentID: envID, action: action)
        frames.botSettings.updateLocalProactiveDiscordToken(environmentID: envID, configured: !trimmed.isEmpty)
    }

    public func unmuteSettingsBotProactiveSource(
        environmentID: String,
        kind: String,
        sourceID: String
    ) async throws {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to unmute proactive sources."
        )
        let normalizedKind = kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard Self.allowedProactiveSourceKinds.contains(normalizedKind) else {
            throw GoatCoreError.rpcFailure(message: "Unknown proactive source kind.")
        }
        _ = try await callProactiveRPC(
            environmentID: envID,
            action: [
                "action": "mute_source",
                "kind": normalizedKind,
                "sourceId": sourceID,
                "muted": false,
            ]
        )
    }

    private func callProactiveRPC(environmentID: String, action: [String: Any]) async throws -> [String: Any] {
        let raw = try await performCanonicalRPC(
            environmentID: environmentID,
            method: "proactive_action",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["action": action]),
            clientRequestID: UUID().uuidString
        )
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(raw) else {
            return [:]
        }
        return (root["proactive"] as? [String: Any]) ?? root
    }

    private static func parseModelChoice(
        _ obj: [String: Any]?,
        catalog: [SettingsBotModelChoice]
    ) -> SettingsBotModelChoice? {
        guard let obj,
              let instanceID = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["instanceId"]),
              let model = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["model"]) else {
            return nil
        }
        let matched = catalog.first(where: { $0.instanceID == instanceID && $0.model == model })
        let options = parseModelOptions(obj["options"] as? [[String: Any]] ?? [])
        return SettingsBotModelChoice(
            instanceID: instanceID,
            model: model,
            label: matched?.label ?? model,
            providerLabel: matched?.providerLabel ?? instanceID.capitalized,
            options: options
        )
    }

    private static func parseModelOptions(_ raw: [[String: Any]]) -> [SettingsBotModelOption] {
        raw.compactMap { entry in
            guard let id = LiveGoatCoreClientBotSettingsStore.nonEmpty(entry["id"]) else { return nil }
            if let boolVal = entry["value"] as? Bool {
                return SettingsBotModelOption(id: id, value: .boolean(boolVal))
            }
            if let strVal = entry["value"] as? String {
                return SettingsBotModelOption(id: id, value: .text(strVal))
            }
            return nil
        }
    }

    private static func encodeModelSelection(_ selection: SettingsBotModelChoice) -> [String: Any] {
        var obj: [String: Any] = [
            "instanceId": selection.instanceID,
            "model": selection.model,
        ]
        if !selection.options.isEmpty {
            obj["options"] = selection.options.map { opt -> [String: Any] in
                switch opt.value {
                case .text(let s): return ["id": opt.id, "value": s]
                case .boolean(let b): return ["id": opt.id, "value": b]
                }
            }
        }
        return obj
    }

    private static func parseFallbackConsent(
        _ obj: [String: Any]?,
        catalog: [SettingsBotModelChoice]
    ) -> SettingsBotFallbackConsent? {
        guard let obj,
              let fromProvider = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["fromProvider"]),
              let selection = parseModelChoice(obj["selection"] as? [String: Any], catalog: catalog),
              let scope = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["scope"]) else {
            return nil
        }
        let date = LiveGoatCoreClientBotSettingsStore.nonEmpty(obj["consentedAt"])
            .flatMap(parseRFC3339Date) ?? Date()
        return SettingsBotFallbackConsent(
            fromProvider: fromProvider,
            selection: selection,
            consentedAt: date,
            scope: scope
        )
    }

    private static func parseRFC3339Date(_ raw: String) -> Date? {
        let withFrac = ISO8601DateFormatter()
        withFrac.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let d = withFrac.date(from: raw) { return d }
        let plain = ISO8601DateFormatter()
        plain.formatOptions = [.withInternetDateTime]
        return plain.date(from: raw)
    }

    private static func formatRFC3339(_ date: Date) -> String {
        let fmt = ISO8601DateFormatter()
        fmt.formatOptions = [.withInternetDateTime]
        return fmt.string(from: date)
    }
}
