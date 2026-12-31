import Foundation

/// Pure wire parsers and encoders for `LiveGoatCoreClientBotSettingsStore`
/// (`phone_hello`, `settings.proactiveBot`, `settings.goatBotHome`, `host_status.poolBrain`, `providers`).
extension LiveGoatCoreClientBotSettingsStore {
    struct ParsedHostStatus {
        let mobileRoutineCrud: Bool
        let timeZone: String?
        let botChannels: Bool
        let slackChannel: Bool
        let botModelPolicy: Bool
        let botProposals: Bool
        let artifactsSupported: Bool
        let poolBrainSupported: Bool
        let poolBrainPrimarySetNodeID: String?
        let poolBrainPrimaryNodeID: String?
        let poolBrainAnsweringNodeID: String?
        let poolOwner: LiveBotPoolOwner?
        /// True whenever `poolOwner` or `poolMain` is present (non-null) in `host_status`, even while `phase != "ready"`.
        let poolPresent: Bool
        /// The host takes `send_input.quotedMessage` and `rewind_branch.editedInputId`.
        let quotedReply: Bool
    }

    static func parseHostStatus(_ root: [String: Any]) -> ParsedHostStatus {
        let routineCapability = root["mobileRoutineCrud"] as? NSNumber
        let mobileRoutineCrud = routineCapability.map {
            CFGetTypeID($0) == CFBooleanGetTypeID() && $0.boolValue
        } ?? false
        let poolObj = root["poolBrain"] as? [String: Any]
        let hasPoolOwner = !isAbsentOrNull(root["poolOwner"])
        let hasPoolMain = !isAbsentOrNull(root["poolMain"])
        return ParsedHostStatus(
            mobileRoutineCrud: mobileRoutineCrud,
            timeZone: root["timeZone"] as? String,
            botChannels: (root["botChannels"] as? Bool) ?? false,
            slackChannel: (root["slackChannel"] as? Bool) ?? false,
            botModelPolicy: (root["botModelPolicy"] as? Bool) ?? false,
            botProposals: (root["botProposals"] as? Bool) ?? false,
            artifactsSupported: (root["artifacts"] as? Bool) ?? false,
            poolBrainSupported: poolObj != nil,
            poolBrainPrimarySetNodeID: parseNodeID(poolObj?["primarySet"]),
            poolBrainPrimaryNodeID: parseNodeID(poolObj?["primary"]),
            poolBrainAnsweringNodeID: parseNodeID(poolObj?["answering"]),
            poolOwner: LiveBotPoolOwner.parse(from: root),
            poolPresent: hasPoolOwner || hasPoolMain,
            quotedReply: (root["quotedReply"] as? Bool) ?? false
        )
    }

    struct ParsedHelloCapabilities {
        let hostMemory: Bool
        let botModelPolicy: Bool
        let goatBotHome: Bool
        let channelLedger: Bool
        var quotedReply = false
    }

    static func parseHelloCapabilities(_ raw: Any?) -> ParsedHelloCapabilities {
        if let arr = raw as? [Any] {
            let caps = Set(arr.compactMap { $0 as? String })
            return ParsedHelloCapabilities(
                hostMemory: caps.contains("host_memory"),
                botModelPolicy: caps.contains("bot_model_policy/1"),
                goatBotHome: caps.contains("goatBotHome") || caps.contains("goat_bot_home") || caps.contains("goat_bot_home/1"),
                channelLedger: true,
                quotedReply: caps.contains("quoted_reply/1")
            )
        }
        if let dict = raw as? [String: Any] {
            return ParsedHelloCapabilities(
                hostMemory: (dict["host_memory"] as? Bool) ?? (dict["hostMemory"] as? Bool) ?? false,
                botModelPolicy: (dict["botModelPolicy"] as? Bool) ?? (dict["bot_model_policy/1"] as? Bool) ?? false,
                goatBotHome: (dict["goatBotHome"] as? Bool) ?? (dict["goat_bot_home"] as? Bool) ?? false,
                channelLedger: (dict["channelLedger"] as? Bool) ?? true,
                quotedReply: (dict["quotedReply"] as? Bool) ?? (dict["quoted_reply/1"] as? Bool) ?? false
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
            enabled: true,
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
                githubEnabled: true,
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
            nudgeCooldownMinutes: (obj["nudgeCooldownMinutes"] as? NSNumber)?.intValue ?? def.nudgeCooldownMinutes,
            deliveryMode: obj["deliveryMode"] as? String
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
        if let deliveryMode = settings.deliveryMode {
            obj["deliveryMode"] = deliveryMode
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
            let providerLabel = SettingsProviderAccountsSelection.displayName(
                driver: driver, instanceID: instanceID, displayName: nonEmpty(provider["displayName"]),
                accountName: nonEmpty(provider["accountName"]), modelRoute: nil
            )
            let probe = provider["probe"] as? [String: Any]
            let rawModels = dictionaryArray(probe?["models"]) ?? dictionaryArray(provider["models"]) ?? []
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

    static func isAbsentOrNull(_ raw: Any?) -> Bool {
        raw == nil || raw is NSNull
    }

    static func dictionaryArray(_ raw: Any?) -> [[String: Any]]? {
        guard let arr = raw as? [Any] else { return nil }
        return arr.compactMap { $0 as? [String: Any] }
    }

    static func stringArray(_ raw: Any?) -> [String] {
        (raw as? [Any])?.compactMap { $0 as? String } ?? []
    }

    static func parseHostNotificationSettings(_ obj: [String: Any]) -> HostNotificationSettings {
        let quietHours: HostQuietHours? = (obj["quietHours"] as? [String: Any]).map { q in
            HostQuietHours(
                enabled: (q["enabled"] as? Bool) ?? false,
                start: (q["start"] as? String) ?? "22:00",
                end: (q["end"] as? String) ?? "08:00",
                timezone: (q["timezone"] as? String).flatMap { $0.isEmpty ? nil : $0 }
            )
        }
        return HostNotificationSettings(
            quietHours: quietHours,
            turnCompleteMode: (obj["turnCompleteMode"] as? String).flatMap(TurnCompleteNotificationMode.init(rawValue:)) ?? .unfocused,
            phoneOnlyWhenAway: (obj["phoneOnlyWhenAway"] as? Bool) ?? false,
            awayAfterSecs: (obj["awayAfterSecs"] as? Int) ?? 60,
            heldEscalationSecs: (obj["heldEscalationSecs"] as? Int) ?? 30,
            muteExemptNeedsYou: (obj["muteExemptNeedsYou"] as? Bool) ?? true,
            agentScope: (obj["agentScope"] as? String).flatMap(AgentNotificationScope.init(rawValue:))
        )
    }

    static func parseThreadServerSettings(_ obj: [String: Any], canWrite: Bool) -> SettingsThreadServerSettings {
        SettingsThreadServerSettings(
            autoResumeLimitedThreads: (obj["autoResumeLimitedThreads"] as? Bool) ?? false,
            snoozeLimitedThreads: (obj["snoozeLimitedThreads"] as? Bool) ?? false,
            autoSettleOnMerge: (obj["sidebarAutoSettleOnMerge"] as? Bool) ?? true,
            autoSettleAfterDays: (obj["sidebarAutoSettleAfterDays"] as? Int) ?? (obj["autoSettleAfterDays"] as? Int),
            canWrite: canWrite
        )
    }

    static func parseFleetMachineRow(_ row: [String: Any], homeID: String?) -> LiveHubFleetNodeRecord? {
        let statusObj = row["status"] as? [String: Any]
        let machineObj = (statusObj?["machine"] as? [String: Any]) ?? (row["machine"] as? [String: Any])
        guard let id = nonEmpty(machineObj?["nodeId"]) ?? nonEmpty(row["nodeId"]) ?? nonEmpty(row["id"]) else { return nil }
        if (statusObj?["hidden"] as? Bool) == true || (row["hidden"] as? Bool) == true { return nil }
        let name = nonEmpty(machineObj?["name"]) ?? nonEmpty(row["name"]) ?? nonEmpty(row["label"]) ?? id
        let state = (nonEmpty(statusObj?["state"]) ?? nonEmpty(row["state"]) ?? nonEmpty(row["status"]) ?? "").lowercased()
        let online = (row["online"] as? Bool) ?? (row["connected"] as? Bool) ?? (state == "online" || state == "connected")
        let isLocalHostEntry = statusObj != nil && nonEmpty(row["penNodeId"]) == nil && isAbsentOrNull(statusObj?["link"])
        let isHub = (row["isHub"] as? Bool) ?? (id == homeID) || isLocalHostEntry
        let linkObj = statusObj?["link"] as? [String: Any]
        let pathObj = row["path"] as? [String: Any]
        let transport = nonEmpty(linkObj?["kind"]) ?? nonEmpty(pathObj?["kind"]) ?? nonEmpty(row["transport"]) ?? nonEmpty(row["routeKind"])
        let routeItems = stringArray(row["routes"])
        let routes = (routeItems.isEmpty ? nil : routeItems.joined(separator: ", ")) ?? nonEmpty(pathObj?["detail"])
        let lastSeen = nonEmpty(statusObj?["lastSeenAt"]) ?? nonEmpty(row["lastSeenAt"]) ?? nonEmpty(row["lastSeenText"])
        let enabledFlag = (statusObj?["enabled"] as? Bool) ?? (row["enabled"] as? Bool)
        let classes = stringArray(row["classes"])
        let classBadges = classes.isEmpty ? stringArray(row["classBadges"]) : classes
        let missingClis = stringArray(row["missingClis"])
        let missingCLIs = missingClis.isEmpty ? stringArray(row["missingCLIs"]) : missingClis
        return LiveHubFleetNodeRecord(
            nodeID: id, name: name, isOnline: online, isHub: isHub,
            transportSummary: transport, routesSummary: routes, lastSeenText: lastSeen,
            classBadges: classBadges.uniqued(),
            facts: stringArray(row["facts"]),
            missingCLIs: missingCLIs,
            childOptIn: (row["childOptIn"] as? Bool) ?? enabledFlag,
            removable: (row["removable"] as? Bool) ?? !isHub
        )
    }

    static func parseFleetPeers(from root: [String: Any], existing: [LiveHubFleetNodeRecord]) -> [LiveHubFleetNodeRecord]? {
        let snapshotObj = (root["snapshot"] as? [String: Any]) ?? root
        let homeID = nonEmpty(root["homeNodeId"]) ?? nonEmpty((snapshotObj["home"] as? [String: Any])?["nodeId"])
        if (root["type"] as? String) == "fleet_delta" || !isAbsentOrNull(root["updated"]) || !isAbsentOrNull(root["removed"]) {
            var map = Dictionary(existing.map { ($0.nodeID, $0) }, uniquingKeysWith: { _, latest in latest })
            for id in stringArray(root["removed"]) { map.removeValue(forKey: id) }
            for row in dictionaryArray(root["updated"]) ?? [] {
                if let parsed = parseFleetMachineRow(row, homeID: homeID) { map[parsed.nodeID] = parsed }
            }
            return map.values.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
        }
        guard let rawMachines = dictionaryArray(snapshotObj["machines"]) ?? dictionaryArray(snapshotObj["nodes"]) ?? dictionaryArray(snapshotObj["peers"]) else { return nil }
        return ThreadBoardViewModel.deduplicateLatest(rawMachines.compactMap { parseFleetMachineRow($0, homeID: homeID) })
    }
}

/// Complete Pool Owner snapshot parsed from `HostFrame::HostStatus.poolOwner`.
struct LiveBotPoolOwner: Equatable, Sendable {
    let clusterID: String
    let nodeID: String
    let generation: String
    let rosterRevision: String
    let roster: [String: String]
    let poolMainNodeID: String?
    let poolMainBotID: String?

    var isRemoteHub: Bool { poolMainNodeID != nil }
    var wireExpectedPoolOwner: [String: String] {
        ["clusterId": clusterID, "nodeId": nodeID, "generation": generation, "rosterRevision": rosterRevision]
    }
    func contains(botID: String) -> Bool { roster.values.contains(botID) }

    static func parse(from hostStatusRoot: [String: Any]) -> LiveBotPoolOwner? {
        guard let ownerObj = hostStatusRoot["poolOwner"] as? [String: Any],
              (ownerObj["phase"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "ready",
              let clusterID = LiveGoatCoreClientBotSettingsStore.nonEmpty(ownerObj["clusterId"]),
              let nodeID = LiveGoatCoreClientBotSettingsStore.nonEmpty(ownerObj["nodeId"]),
              let generation = parsePositiveCounterString(ownerObj["generation"]),
              let rosterRevision = parsePositiveCounterString(ownerObj["rosterRevision"]) else { return nil }
        if let vNum = ownerObj["v"] as? NSNumber, vNum.intValue != 1 { return nil }
        let mainObj = hostStatusRoot["poolMain"] as? [String: Any]
        let poolMainNodeID = LiveGoatCoreClientBotSettingsStore.nonEmpty(mainObj?["nodeId"])
        if let poolMainNodeID, poolMainNodeID != nodeID { return nil }
        return LiveBotPoolOwner(
            clusterID: clusterID, nodeID: nodeID, generation: generation, rosterRevision: rosterRevision,
            roster: (ownerObj["roster"] as? [String: Any])?.compactMapValues { LiveGoatCoreClientBotSettingsStore.nonEmpty($0) } ?? [:],
            poolMainNodeID: poolMainNodeID,
            poolMainBotID: LiveGoatCoreClientBotSettingsStore.nonEmpty(mainObj?["botId"])
        )
    }

    private static func parsePositiveCounterString(_ raw: Any?) -> String? {
        if let str = raw as? String {
            let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
            guard let val = UInt64(trimmed), val > 0, String(val) == trimmed else { return nil }
            return trimmed
        }
        if let num = raw as? NSNumber, CFGetTypeID(num) != CFBooleanGetTypeID(), num.uint64Value > 0 {
            return String(num.uint64Value)
        }
        return nil
    }
}

/// Logical-clock home claim matching `packages/contracts/src/settings.ts` (`GoatBotHomeClaim`).
struct GoatBotHomeClaim: Equatable, Sendable {
    let environmentID: String
    let claimedAt: Int64
    let claimID: String

    static func compare(_ lhs: GoatBotHomeClaim, _ rhs: GoatBotHomeClaim) -> Int {
        if lhs.claimedAt != rhs.claimedAt { return lhs.claimedAt < rhs.claimedAt ? -1 : 1 }
        return lhs.claimID == rhs.claimID ? 0 : (lhs.claimID < rhs.claimID ? -1 : 1)
    }

    static func makeNext(
        environmentID: String, nowMs: Int64, observedMax: GoatBotHomeClaim?,
        randomID: () -> String = { UUID().uuidString }
    ) -> GoatBotHomeClaim {
        let logical = observedMax.map { $0.claimedAt < Int64.max ? $0.claimedAt + 1 : Int64.max } ?? 0
        return GoatBotHomeClaim(environmentID: environmentID, claimedAt: max(max(0, nowMs), logical), claimID: randomID())
    }

    var wireObject: [String: Any] { ["environmentId": environmentID, "claimedAt": claimedAt, "claimId": claimID] }
}
