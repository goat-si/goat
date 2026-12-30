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
        guard let mainBot = Self.mainBot(rawBots),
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
        }.uniqued { $0.selection.sameSelection(as: $1.selection) }

        let connected = botSettingsMachineSnapshot().statuses[envID] == .online
        let latestSnap = frames.botSettings.snapshot(for: envID)
        // Fast replies travel in the row's two routing words: "reception" is on, "session" is off.
        let fastReplies = frames.botSettings.botWork.keepsFastReplies(environmentID: envID)
            ? Self.fastRepliesOn(mainBot["fastRouting"]) : nil
        return SettingsBotModelsSnapshot(
            environmentID: envID,
            botID: botID,
            connected: connected,
            writable: latestSnap.canOperate(connected: connected),
            selected: selected,
            choices: choices,
            backupsSupported: latestSnap.supportsBotModelPolicy,
            fallbacks: fallbacks,
            sessionRouting: fastReplies.map { $0 ? "reception" : "session" },
            autoPlacement: nil,
            // The one routing row saves with update_bot, which needs operate.
            settingsWritable: latestSnap.canOperate(connected: connected)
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
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to change bot routing settings."
        )
        // GOAT 2 has no v1 `channelAutoPlacement`, and an older host drops `fastRouting`.
        guard case .sessionRouting(let routing) = update,
              frames.botSettings.botWork.keepsFastReplies(environmentID: envID) else {
            throw GoatCoreError.rpcFailure(message: "This host does not support legacy bot routing settings.")
        }
        let profiles = try await fetchRawBotProfiles(environmentID: envID)
        guard let mainBot = Self.mainBot(profiles),
              let botID = LiveGoatCoreClientBotSettingsStore.nonEmpty(mainBot["botId"]) else {
            throw GoatCoreError.rpcFailure(message: "No GOAT Bot profile found on this computer.")
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "botId": botID,
                "fastRouting": Self.fastRouting(mainBot["fastRouting"], isOn: routing != "session"),
            ]),
            clientRequestID: UUID().uuidString
        )
        if let bot = LiveGoatCoreClientProjections.parseJSONObject(raw)?["bot"] as? [String: Any] {
            frames.botSettings.upsertBotProfileObject(environmentID: envID, botObject: bot)
        }
    }

    /// The settings show and save the same bot.
    private static func mainBot(_ profiles: [[String: Any]]) -> [String: Any]? {
        profiles.first { ($0["role"] as? String)?.lowercased() == "main" } ?? profiles.first
    }

    static func fastRepliesOn(_ saved: Any?) -> Bool { ((saved as? [String: Any])?["enabled"] as? Bool) ?? false }

    /// The host replaces the whole setting, so the chosen fast model and the effort choice go along unchanged.
    static func fastRouting(_ saved: Any?, isOn: Bool) -> [String: Any] {
        var routing = (saved as? [String: Any]) ?? [:]
        routing["enabled"] = isOn
        return routing
    }

    // MARK: - Proactive Bot (`proactive_action` + `update_settings.proactiveBot`)

    public func loadSettingsBotProactive(environmentID: String) async throws -> SettingsBotProactiveSnapshot {
        let state = botSettingsMachineSnapshot()
        guard let rec = state.records[environmentID] else {
            throw GoatCoreError.environmentOffline(environmentID: botSettingsDisplayName(for: environmentID, record: nil))
        }
        let connected = state.statuses[environmentID] == .online
        let computer = botSettingsDisplayName(for: environmentID, record: rec)
        if connected, frames.botSettings.snapshot(for: environmentID).proactiveSettings == nil {
            _ = await frames.botSettings.waitForSettings(
                environmentID: environmentID,
                timeoutNanoseconds: 1_500_000_000,
                isStillConnected: { [weak self] in
                    self?.botSettingsMachineSnapshot().statuses[environmentID] == .online
                }
            )
        }
        let envSnap = frames.botSettings.snapshot(for: environmentID)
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
        let rawProfiles = (try? await fetchRawBotProfiles(environmentID: environmentID)) ?? []
        let mainProfile = Self.mainBot(rawProfiles)
        let supportsWorkMachines = frames.botSettings.botWork.keepsWorkMachines(environmentID: environmentID)
        let workMachines = ([SettingsBotProactiveWorkMachine(id: environmentID, label: computer, online: finalConnected)]
            + latestSnap.fleetPeers.map { SettingsBotProactiveWorkMachine(id: $0.nodeID, label: $0.name, online: $0.isOnline) })
            .reduce(into: [SettingsBotProactiveWorkMachine]()) { result, machine in
                if !result.contains(where: { $0.id == machine.id }) { result.append(machine) }
            }
        return SettingsBotProactiveSnapshot(
            environmentID: environmentID,
            computer: computer,
            connected: finalConnected,
            canWrite: latestSnap.canWriteSettings(connected: finalConnected),
            canOperate: latestSnap.canOperate(connected: finalConnected),
            discordTokenConfigured: discordConfigured,
            settings: latestSnap.proactiveSettings ?? LiveGoatCoreClientBotSettingsStore.defaultProactiveSettings(),
            audit: audit,
            settingsLoaded: latestSnap.proactiveSettings != nil,
            supportsWorkMachines: supportsWorkMachines,
            workMachineID: LiveGoatCoreClientBotSettingsStore.nonEmpty(mainProfile?["defaultWorkMachineId"]),
            workMachines: workMachines
        )
    }

    public func setSettingsBotProactiveWorkMachine(environmentID: String, machineID: String?) async throws {
        let envID = try requireOperableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to change the bot work machine."
        )
        guard frames.botSettings.botWork.keepsWorkMachines(environmentID: envID) else {
            throw GoatCoreError.rpcFailure(message: "This host does not support bot work machine settings.")
        }
        let profiles = try await fetchRawBotProfiles(environmentID: envID)
        guard let main = Self.mainBot(profiles),
              let botID = LiveGoatCoreClientBotSettingsStore.nonEmpty(main["botId"]) else {
            throw GoatCoreError.rpcFailure(message: "No GOAT Bot profile found on this computer.")
        }
        var params: [String: Any] = ["botId": botID]
        // Null goes back to the host's own choice.
        params["defaultWorkMachineId"] = LiveGoatCoreClientBotSettingsStore.nonEmpty(machineID) ?? NSNull()
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "update_bot",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        if let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
           let bot = root["bot"] as? [String: Any] {
            frames.botSettings.upsertBotProfileObject(environmentID: envID, botObject: bot)
        }
    }

    public func saveSettingsBotProactive(
        environmentID: String,
        settings: SettingsBotProactiveSettings
    ) async throws {
        let envID = try requireWritableBotSettingsEnvironment(
            environmentID,
            message: "Permission required to save proactive settings."
        )
        // The host replaces the whole object, so nothing is sent before its own values have arrived.
        guard let current = frames.botSettings.snapshot(for: envID).proactiveSettings else {
            throw GoatCoreError.rpcFailure(message: "Couldn't load Proactive Bot settings. Try again.")
        }
        var settings = settings
        settings.deliveryMode = current.deliveryMode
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
            action: ["action": "run_now", "forceIncludeRecent": true]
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
        if var local = frames.botSettings.snapshot(for: envID).proactiveSettings {
            switch normalizedKind {
            case "threads": local.mutedProjects.removeAll { $0 == sourceID }
            case "github": local.mutedRepos.removeAll { $0 == sourceID }
            case "slack", "discord": local.mutedChannels.removeAll { $0 == sourceID }
            default: break
            }
            frames.botSettings.updateLocalProactiveSettings(environmentID: envID, settings: local)
        }
    }

    // MARK: - Proactive Briefings (GOAT Bot Chat Parity)

    /// Thread-safe metadata cache mapping `(environmentID, briefingID, causeKey)` -> `(sourceKind, muteSourceID)`
    /// so `goatBotMuteBriefingItem` can construct the exact wire `mute_source` payload.
    private enum ProactiveBriefingMuteMetaCache {
        private static let lock = NSLock()
        private static let maxEntries = 256
        nonisolated(unsafe) private static var entries: [String: (kind: String, sourceID: String)] = [:]
        nonisolated(unsafe) private static var order: [String] = []

        static func store(
            environmentID: String,
            briefingID: String,
            causeKey: String,
            kind: String,
            sourceID: String
        ) {
            let key = "\(environmentID)|\(briefingID)|\(causeKey)"
            lock.withLock {
                if entries[key] == nil { order.append(key) }
                entries[key] = (kind: kind, sourceID: sourceID)
                while order.count > maxEntries {
                    let evicted = order.removeFirst()
                    entries.removeValue(forKey: evicted)
                }
            }
        }

        static func lookup(
            environmentID: String,
            briefingID: String,
            causeKey: String
        ) -> (kind: String, sourceID: String)? {
            let key = "\(environmentID)|\(briefingID)|\(causeKey)"
            return lock.withLock { entries[key] }
        }
    }

    static func isUnreadProactiveBriefing(_ entry: [String: Any]) -> Bool {
        if let status = entry["status"] as? String { return status == "unread" }
        return (entry["dismissedAtMs"] == nil || entry["dismissedAtMs"] is NSNull)
            && (entry["readAtMs"] == nil || entry["readAtMs"] is NSNull)
    }

    /// The unread briefing of the main bot: the one the host pushed last, else the newest unread one it lists
    /// (web ProactiveBriefingCard.tsx:84-98). A listed one the push already calls read stays away.
    func fetchActiveProactiveBriefing(environmentID: String, rawBotID: String) async -> GoatBotBriefing? {
        let pushed = frames.botSettings.proactive.latest(environmentID: environmentID)
        if let pushed, let briefing = projectBriefing(pushed, environmentID: environmentID, rawBotID: rawBotID) { return briefing }
        guard let res = try? await callProactiveRPC(
            environmentID: environmentID, action: ["action": "list_briefings", "limit": 10]
        ) else { return nil }
        let settled = LiveGoatCoreClientBotSettingsStore.nonEmpty(pushed?["id"])
        return ((res["briefings"] as? [[String: Any]]) ?? []).lazy
            .filter { settled == nil || LiveGoatCoreClientBotSettingsStore.nonEmpty($0["id"]) != settled }
            .compactMap { self.projectBriefing($0, environmentID: environmentID, rawBotID: rawBotID) }.first
    }

    /// Nil for a briefing that is read, dismissed or another bot's.
    func projectBriefing(_ selected: [String: Any], environmentID: String, rawBotID: String) -> GoatBotBriefing? {
        let owner = (LiveGoatCoreClientBotSettingsStore.nonEmpty(selected["botId"]) ?? "").lowercased()
        guard Self.isUnreadProactiveBriefing(selected),
              ["", "goat", "main", rawBotID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()].contains(owner),
              let briefingID = LiveGoatCoreClientBotSettingsStore.nonEmpty(selected["id"]) else { return nil }
        let kindRaw = (selected["kind"] as? String)?.lowercased() ?? ""
        let kind: GoatBotBriefingKind = kindRaw.contains("nudge") ? .contextualNudge : .morningBriefing
        let triggerRaw = ((selected["trigger"] as? String) ?? (selected["triggerKind"] as? String))?.lowercased() ?? ""
        let trigger: GoatBotBriefingTrigger
        switch triggerRaw {
        case "event": trigger = .event
        case "manual": trigger = .manual
        default: trigger = .schedule
        }
        let title = LiveGoatCoreClientBotSettingsStore.nonEmpty(selected["title"]) ?? kind.label
        let summary = (selected["summary"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let rawItems = (selected["items"] as? [[String: Any]]) ?? []
        let items: [GoatBotBriefingItem] = rawItems.compactMap { item in
            guard let causeKey = LiveGoatCoreClientBotSettingsStore.nonEmpty(item["causeKey"]) else {
                return nil
            }
            let sourceKind = LiveGoatCoreClientBotSettingsStore.nonEmpty(item["sourceKind"])?.lowercased()
            let muteSourceID = LiveGoatCoreClientBotSettingsStore.nonEmpty(item["muteSourceId"])
            if let sourceKind, let muteSourceID, Self.allowedProactiveSourceKinds.contains(sourceKind) {
                ProactiveBriefingMuteMetaCache.store(
                    environmentID: environmentID,
                    briefingID: briefingID,
                    causeKey: causeKey,
                    kind: sourceKind,
                    sourceID: muteSourceID
                )
            }
            let sourceLabel = LiveGoatCoreClientBotSettingsStore.nonEmpty(item["sourceLabel"])
                ?? sourceKind?.capitalized
                ?? "Update"
            let itemTitle = LiveGoatCoreClientBotSettingsStore.nonEmpty(item["title"]) ?? causeKey
            let itemSummary = (item["summary"] as? String) ?? ""
            let whySurfaced = (item["whySurfaced"] as? String) ?? ""
            let rawThreadID = LiveGoatCoreClientBotSettingsStore.nonEmpty(item["threadId"])
            let scopedThreadID = rawThreadID.map { raw in
                HostScopedThreadID.parse(raw) != nil
                    ? raw
                    : HostScopedThreadID.format(environmentID: environmentID, threadID: raw)
            }
            let externalURL = LiveGoatCoreClientBotSettingsStore.nonEmpty(item["externalUrl"])
                .flatMap(URL.init(string:))
            return GoatBotBriefingItem(
                causeKey: causeKey,
                sourceLabel: sourceLabel,
                title: itemTitle,
                summary: itemSummary,
                whySurfaced: whySurfaced,
                threadID: scopedThreadID,
                externalURL: externalURL,
                muteSourceID: muteSourceID
            )
        }
        let sourcesScanned = (selected["sourcesScanned"] as? [String]) ?? []
        let incompleteSources = (selected["incompleteSources"] as? [String]) ?? []
        return GoatBotBriefing(
            id: briefingID,
            kind: kind,
            title: title,
            summary: summary,
            items: items,
            trigger: trigger,
            sourcesScanned: sourcesScanned,
            incompleteSources: incompleteSources
        )
    }

    public func goatBotDismissBriefing(botID: String, briefingID: String) async throws {
        let target = try confirmedBotTarget(botID, thread: nil)
        let envID = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: "Permission required to dismiss proactive briefings."
        )
        let trimmed = briefingID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid briefing ID.")
        }
        _ = try await callProactiveRPC(
            environmentID: envID,
            action: [
                "action": "dismiss_briefing",
                "briefingId": trimmed,
            ]
        )
        frames.botSettings.proactive.settle(environmentID: envID, briefingID: trimmed)
    }

    public func goatBotSnoozeBriefingItem(
        botID: String,
        briefingID: String,
        causeKey: String,
        duration: GoatBotSnoozeDuration
    ) async throws {
        let target = try confirmedBotTarget(botID, thread: nil)
        let envID = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: "Permission required to snooze briefing items."
        )
        let trimmedKey = causeKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedKey.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid briefing item key.")
        }
        let untilDate = Self.snoozeUntilDate(duration: duration, now: Date())
        let untilMs = Int64(saturating: (untilDate.timeIntervalSince1970 * 1000.0).rounded())
        _ = try await callProactiveRPC(
            environmentID: envID,
            action: [
                "action": "snooze_item",
                "causeKey": trimmedKey,
                "untilMs": untilMs,
            ]
        )
    }

    public func goatBotMuteBriefingItem(botID: String, briefingID: String, causeKey: String) async throws {
        let target = try confirmedBotTarget(botID, thread: nil)
        let envID = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: "Permission required to mute proactive sources."
        )
        let trimmedKey = causeKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedKey.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid briefing item key.")
        }
        let resolved: (kind: String, sourceID: String)? =
            ProactiveBriefingMuteMetaCache.lookup(
                environmentID: envID,
                briefingID: briefingID,
                causeKey: trimmedKey
            ) ?? Self.inferProactiveMuteTarget(fromCauseKey: trimmedKey)
        guard let resolved, Self.allowedProactiveSourceKinds.contains(resolved.kind) else {
            throw GoatCoreError.rpcFailure(message: "Unable to resolve proactive source for mute.")
        }
        _ = try await callProactiveRPC(
            environmentID: envID,
            action: [
                "action": "mute_source",
                "kind": resolved.kind,
                "sourceId": resolved.sourceID,
                "muted": true,
            ]
        )
    }

    public func goatBotMarkBriefingRead(botID: String, briefingID: String) async throws {
        let target = try confirmedBotTarget(botID, thread: nil)
        let envID = try requireOperableBotSettingsEnvironment(
            target.transportEnvironmentID,
            message: "Permission required to update proactive briefings."
        )
        let trimmed = briefingID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        _ = try await callProactiveRPC(
            environmentID: envID,
            action: [
                "action": "mark_briefing_read",
                "briefingId": trimmed,
            ]
        )
        frames.botSettings.proactive.settle(environmentID: envID, briefingID: trimmed)
    }

    private static func snoozeUntilDate(duration: GoatBotSnoozeDuration, now: Date) -> Date {
        switch duration {
        case .oneHour:
            return now.addingTimeInterval(3_600)
        case .fourHours:
            return now.addingTimeInterval(4 * 3_600)
        case .tomorrowMorning:
            var cal = Calendar.current
            cal.timeZone = .current
            if let tomorrow = cal.date(byAdding: .day, value: 1, to: now),
               let nineAM = cal.date(bySettingHour: 9, minute: 0, second: 0, of: tomorrow) {
                return nineAM
            }
            return now.addingTimeInterval(12 * 3_600)
        }
    }

    private static func inferProactiveMuteTarget(fromCauseKey causeKey: String) -> (kind: String, sourceID: String)? {
        guard let colon = causeKey.firstIndex(of: ":") else { return nil }
        let rawPrefix = String(causeKey[..<colon]).lowercased()
        let remainder = String(causeKey[causeKey.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !remainder.isEmpty else { return nil }
        let kind: String
        switch rawPrefix {
        case "thread", "threads": kind = "threads"
        case "github", "gh": kind = "github"
        case "slack": kind = "slack"
        case "discord": kind = "discord"
        default: return nil
        }
        let sourceID: String
        if kind == "github", let hash = remainder.firstIndex(of: "#") {
            sourceID = String(remainder[..<hash])
        } else {
            sourceID = remainder
        }
        return sourceID.isEmpty ? nil : (kind: kind, sourceID: sourceID)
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

    static func encodeModelSelection(_ selection: SettingsBotModelChoice) -> [String: Any] {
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
