import Foundation

/// Per-environment host capabilities, granted phone scopes, and live `settings` / `proactive_changed`
/// state cached from `phone_hello`, `host_status`, `settings`, `providers`, and `fleet` frames
/// for `LiveGoatCoreClient`'s `GoatCoreBotSettingsCalling` implementation.
final class LiveGoatCoreClientBotSettingsStore: @unchecked Sendable {
    struct EnvironmentSnapshot: Sendable {
        var phoneHelloReceived = false
        var scopes: Set<String>?
        var hostStatusReceived = false
        var botChannels = false
        var slackChannel = false
        var botModelPolicy = false
        var helloBotModelPolicy = false
        var hostMemory = false
        var poolBrainSupported = false
        var poolBrainPrimarySet: Bool?
        var poolBrainPrimaryNodeID: String?
        var settingsReadIssuePresent = false
        var goatBotAlerts: SettingsBotAlertChoice = .needsYou
        var proactiveSettings: SettingsBotProactiveSettings?
        var proactiveDiscordConfigured: Bool?
        var fleetHomeNodeID: String?
        var modelChoices: [SettingsBotModelChoice] = []

        var supportsBotModelPolicy: Bool {
            botModelPolicy || helloBotModelPolicy
        }

        func canWriteSettings(connected: Bool) -> Bool {
            guard connected, phoneHelloReceived, !settingsReadIssuePresent else { return false }
            guard let scopes else { return true }
            return scopes.contains("settings:write")
        }

        func canOperate(connected: Bool) -> Bool {
            guard connected, phoneHelloReceived else { return false }
            guard let scopes else { return true }
            return scopes.contains("orchestration:operate")
        }
    }

    private let lock = NSLock()
    private var byEnv: [String: EnvironmentSnapshot] = [:]

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            _ = byEnv.removeValue(forKey: environmentID)
        }
    }

    func snapshot(for environmentID: String) -> EnvironmentSnapshot {
        lock.withLock { byEnv[environmentID] ?? EnvironmentSnapshot() }
    }

    func updateLocalAlerts(environmentID: String, choice: SettingsBotAlertChoice) {
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.goatBotAlerts = choice
            byEnv[environmentID] = entry
        }
    }

    func updateLocalProactiveSettings(environmentID: String, settings: SettingsBotProactiveSettings) {
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.proactiveSettings = settings
            byEnv[environmentID] = entry
        }
    }

    func updateLocalProactiveDiscordToken(environmentID: String, configured: Bool) {
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.proactiveDiscordConfigured = configured
            byEnv[environmentID] = entry
        }
    }

    @discardableResult
    func handleFrame(_ frameType: String, root: [String: Any], environmentID: String) -> Bool {
        switch frameType {
        case "phone_hello":
            let hasScopesKey = root.keys.contains("scopes")
            let parsedScopes: Set<String>?
            if hasScopesKey {
                // Fail closed when `scopes` key is present as null or non-[String].
                parsedScopes = (root["scopes"] as? [String]).map(Set.init) ?? Set<String>()
            } else {
                parsedScopes = nil
            }
            let helloObj = root["hello"] as? [String: Any]
            let rawCaps = (helloObj?["capabilities"] as? [String]) ?? (root["capabilities"] as? [String]) ?? []
            let caps = Set(rawCaps)
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.phoneHelloReceived = true
                entry.scopes = parsedScopes
                entry.hostMemory = caps.contains("host_memory")
                entry.helloBotModelPolicy = caps.contains("bot_model_policy/1")
                byEnv[environmentID] = entry
            }
            return false

        case "host_status":
            let botChannels = (root["botChannels"] as? Bool) ?? false
            let slackChannel = (root["slackChannel"] as? Bool) ?? false
            let botModelPolicy = (root["botModelPolicy"] as? Bool) ?? false
            let poolObj = root["poolBrain"] as? [String: Any]
            let poolBrainSupported = poolObj != nil
            let poolBrainPrimarySet = poolObj?["primarySet"] as? Bool
            let poolBrainPrimaryNodeID = Self.nonEmpty((poolObj?["primary"] as? [String: Any])?["nodeId"])
                ?? Self.nonEmpty(poolObj?["primary"])
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.hostStatusReceived = true
                entry.botChannels = botChannels
                entry.slackChannel = slackChannel
                entry.botModelPolicy = botModelPolicy
                entry.poolBrainSupported = poolBrainSupported
                entry.poolBrainPrimarySet = poolBrainPrimarySet
                entry.poolBrainPrimaryNodeID = poolBrainPrimaryNodeID
                byEnv[environmentID] = entry
            }
            return true

        case "settings":
            // Only apply local-host settings frames (remote forwarded settings carry non-null `machine`).
            if let machine = root["machine"], !(machine is NSNull) { return false }
            let settingsObj = root["settings"] as? [String: Any]
            let hasReadIssue = root["settingsReadIssue"].map { !($0 is NSNull) } ?? false
            let parsedAlerts = (settingsObj?["goatBotAlerts"] as? String).flatMap(SettingsBotAlertChoice.init(rawValue:))
            let parsedProactive = (settingsObj?["proactiveBot"] as? [String: Any]).map(Self.parseProactiveSettings)
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.settingsReadIssuePresent = hasReadIssue
                if let parsedAlerts { entry.goatBotAlerts = parsedAlerts }
                if let parsedProactive { entry.proactiveSettings = parsedProactive }
                byEnv[environmentID] = entry
            }
            return true

        case "proactive_changed":
            let statusObj = root["status"] as? [String: Any]
            let discordConfigured = statusObj?["discordTokenConfigured"] as? Bool
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                if let discordConfigured { entry.proactiveDiscordConfigured = discordConfigured }
                byEnv[environmentID] = entry
            }
            return true

        case "fleet", "fleet_summary", "fleet_delta":
            let snapshotObj = (root["snapshot"] as? [String: Any]) ?? root
            let homeObj = snapshotObj["home"] as? [String: Any]
            let hasExplicitHomeKey = root.keys.contains("homeNodeId")
            let homeNodeID = Self.nonEmpty(root["homeNodeId"])
                ?? Self.nonEmpty(homeObj?["nodeId"])
            if let homeNodeID {
                lock.withLock {
                    var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                    entry.fleetHomeNodeID = homeNodeID
                    byEnv[environmentID] = entry
                }
            } else if hasExplicitHomeKey {
                lock.withLock {
                    var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                    entry.fleetHomeNodeID = nil
                    byEnv[environmentID] = entry
                }
            }
            return false

        case "providers":
            guard let providers = root["providers"] as? [[String: Any]] else { return false }
            let targetEnv = Self.nonEmpty((root["machine"] as? [String: Any])?["nodeId"]) ?? environmentID
            let choices = Self.parseBotModelChoices(from: providers)
            lock.withLock {
                var entry = byEnv[targetEnv] ?? EnvironmentSnapshot()
                entry.modelChoices = choices
                byEnv[targetEnv] = entry
            }
            return false

        default:
            return false
        }
    }

    static func defaultProactiveSettings() -> SettingsBotProactiveSettings {
        SettingsBotProactiveSettings(
            enabled: false,
            proactivityLevel: "balanced",
            morningBriefingEnabled: true,
            morningBriefingTime: "08:30",
            morningBriefingWeekdays: [1, 2, 3, 4, 5],
            timezone: nil,
            contextualNudgesEnabled: true,
            paused: false,
            pausedUntilMS: nil,
            sources: SettingsBotProactiveSources(
                threadsEnabled: true,
                githubEnabled: false,
                slackEnabled: false,
                slackChannelIDs: [],
                discordEnabled: false,
                discordChannelIDs: []
            ),
            mutedRepos: [],
            mutedChannels: [],
            mutedProjects: [],
            dailyTokenBudget: 50_000,
            nudgeCooldownMinutes: 30
        )
    }

    static func parseProactiveSettings(_ obj: [String: Any]) -> SettingsBotProactiveSettings {
        let def = defaultProactiveSettings()
        let src = obj["sources"] as? [String: Any] ?? [:]
        let weekdays = (obj["morningBriefingWeekdays"] as? [Any])?.compactMap { ($0 as? NSNumber)?.intValue }
            ?? def.morningBriefingWeekdays
        let pausedUntil = (obj["pausedUntilMs"] as? NSNumber)?.int64Value
        return SettingsBotProactiveSettings(
            enabled: (obj["enabled"] as? Bool) ?? def.enabled,
            proactivityLevel: nonEmpty(obj["proactivityLevel"]) ?? def.proactivityLevel,
            morningBriefingEnabled: (obj["morningBriefingEnabled"] as? Bool) ?? def.morningBriefingEnabled,
            morningBriefingTime: nonEmpty(obj["morningBriefingTime"]) ?? def.morningBriefingTime,
            morningBriefingWeekdays: weekdays,
            timezone: nonEmpty(obj["timezone"]),
            contextualNudgesEnabled: (obj["contextualNudgesEnabled"] as? Bool) ?? def.contextualNudgesEnabled,
            paused: (obj["paused"] as? Bool) ?? def.paused,
            pausedUntilMS: pausedUntil,
            sources: SettingsBotProactiveSources(
                threadsEnabled: (src["threadsEnabled"] as? Bool) ?? def.sources.threadsEnabled,
                githubEnabled: (src["githubEnabled"] as? Bool) ?? def.sources.githubEnabled,
                slackEnabled: (src["slackEnabled"] as? Bool) ?? def.sources.slackEnabled,
                slackChannelIDs: stringArray(src["slackChannelIds"]),
                discordEnabled: (src["discordEnabled"] as? Bool) ?? def.sources.discordEnabled,
                discordChannelIDs: stringArray(src["discordChannelIds"])
            ),
            mutedRepos: stringArray(obj["mutedRepos"]),
            mutedChannels: stringArray(obj["mutedChannels"]),
            mutedProjects: stringArray(obj["mutedProjects"]),
            dailyTokenBudget: (obj["dailyTokenBudget"] as? NSNumber)?.intValue ?? def.dailyTokenBudget,
            nudgeCooldownMinutes: (obj["nudgeCooldownMinutes"] as? NSNumber)?.intValue ?? def.nudgeCooldownMinutes
        )
    }

    static func encodeProactiveSettings(_ settings: SettingsBotProactiveSettings) -> [String: Any] {
        var obj: [String: Any] = [
            "enabled": settings.enabled,
            "proactivityLevel": settings.proactivityLevel,
            "morningBriefingEnabled": settings.morningBriefingEnabled,
            "morningBriefingTime": settings.morningBriefingTime,
            "morningBriefingWeekdays": settings.morningBriefingWeekdays,
            "contextualNudgesEnabled": settings.contextualNudgesEnabled,
            "paused": settings.paused,
            "sources": [
                "threadsEnabled": settings.sources.threadsEnabled,
                "githubEnabled": settings.sources.githubEnabled,
                "slackEnabled": settings.sources.slackEnabled,
                "slackChannelIds": settings.sources.slackChannelIDs,
                "discordEnabled": settings.sources.discordEnabled,
                "discordChannelIds": settings.sources.discordChannelIDs,
            ],
            "mutedRepos": settings.mutedRepos,
            "mutedChannels": settings.mutedChannels,
            "mutedProjects": settings.mutedProjects,
            "dailyTokenBudget": settings.dailyTokenBudget,
            "nudgeCooldownMinutes": settings.nudgeCooldownMinutes,
        ]
        if let tz = settings.timezone?.trimmingCharacters(in: .whitespacesAndNewlines), !tz.isEmpty {
            obj["timezone"] = tz
        }
        if let pausedUntil = settings.pausedUntilMS {
            obj["pausedUntilMs"] = pausedUntil
        }
        return obj
    }

    static func parseBotModelChoices(from providers: [[String: Any]]) -> [SettingsBotModelChoice] {
        var result: [SettingsBotModelChoice] = []
        var seen = Set<String>()
        for provider in providers {
            if let enabled = provider["enabled"] as? Bool, !enabled { continue }
            guard let instanceID = nonEmpty(provider["instanceId"]) ?? nonEmpty(provider["driver"]) else { continue }
            let driver = nonEmpty(provider["driver"]) ?? instanceID
            let providerLabel = nonEmpty(provider["displayName"]) ?? nonEmpty(provider["label"]) ?? driver.capitalized
            let probe = provider["probe"] as? [String: Any]
            let rawModels = (probe?["models"] as? [[String: Any]]) ?? (provider["models"] as? [[String: Any]]) ?? []
            for rawModel in rawModels {
                guard let slug = nonEmpty(rawModel["slug"]) ?? nonEmpty(rawModel["id"]) else { continue }
                let label = nonEmpty(rawModel["label"]) ?? nonEmpty(rawModel["name"]) ?? nonEmpty(rawModel["displayName"]) ?? slug
                let key = "\(instanceID)::\(slug)"
                guard seen.insert(key).inserted else { continue }
                result.append(SettingsBotModelChoice(
                    instanceID: instanceID,
                    model: slug,
                    label: label,
                    providerLabel: providerLabel
                ))
            }
        }
        return result
    }

    static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    static func stringArray(_ raw: Any?) -> [String] {
        (raw as? [Any])?.compactMap { $0 as? String } ?? []
    }
}
