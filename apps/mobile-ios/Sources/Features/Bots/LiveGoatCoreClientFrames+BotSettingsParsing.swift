import Foundation

/// Pure wire parsers and encoders for `LiveGoatCoreClientBotSettingsStore`
/// (`phone_hello`, `settings.proactiveBot`, `settings.goatBotHome`, `host_status.poolBrain`, `providers`).
extension LiveGoatCoreClientBotSettingsStore {
    struct ParsedHelloCapabilities {
        let hostMemory: Bool
        let botModelPolicy: Bool
        let goatBotHome: Bool
        let channelLedger: Bool
    }

    static func parseHelloCapabilities(_ raw: Any?) -> ParsedHelloCapabilities {
        if let arr = raw as? [String] {
            let caps = Set(arr)
            return ParsedHelloCapabilities(
                hostMemory: caps.contains("host_memory"),
                botModelPolicy: caps.contains("bot_model_policy/1"),
                goatBotHome: caps.contains("goatBotHome") || caps.contains("goat_bot_home") || caps.contains("goat_bot_home/1"),
                channelLedger: true
            )
        }
        if let dict = raw as? [String: Any] {
            return ParsedHelloCapabilities(
                hostMemory: (dict["host_memory"] as? Bool) ?? (dict["hostMemory"] as? Bool) ?? false,
                botModelPolicy: (dict["botModelPolicy"] as? Bool) ?? (dict["bot_model_policy/1"] as? Bool) ?? false,
                goatBotHome: (dict["goatBotHome"] as? Bool) ?? (dict["goat_bot_home"] as? Bool) ?? false,
                channelLedger: (dict["channelLedger"] as? Bool) ?? true
            )
        }
        return ParsedHelloCapabilities(hostMemory: false, botModelPolicy: false, goatBotHome: false, channelLedger: true)
    }

    static func parseGoatBotHomeClaim(_ raw: Any?) -> GoatBotHomeClaim? {
        guard let obj = raw as? [String: Any],
              let envID = nonEmpty(obj["environmentId"]),
              let claimID = nonEmpty(obj["claimId"]),
              claimID.count <= 64,
              let num = obj["claimedAt"] as? NSNumber,
              CFGetTypeID(num) != CFBooleanGetTypeID() else {
            return nil
        }
        let val = num.int64Value
        guard val >= 0 else { return nil }
        return GoatBotHomeClaim(environmentID: envID, claimedAt: val, claimID: claimID)
    }

    static func parseNodeID(_ raw: Any?) -> String? {
        if let str = nonEmpty(raw) { return str }
        if let dict = raw as? [String: Any] { return nonEmpty(dict["nodeId"]) }
        return nil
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
