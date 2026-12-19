import Foundation

/// Logical-clock home claim matching `packages/contracts/src/settings.ts` (`GoatBotHomeClaim`).
struct GoatBotHomeClaim: Equatable, Sendable {
    let environmentID: String
    let claimedAt: Int64
    let claimID: String

    static func compare(_ lhs: GoatBotHomeClaim, _ rhs: GoatBotHomeClaim) -> Int {
        if lhs.claimedAt != rhs.claimedAt {
            return lhs.claimedAt < rhs.claimedAt ? -1 : 1
        }
        if lhs.claimID == rhs.claimID { return 0 }
        return lhs.claimID < rhs.claimID ? -1 : 1
    }

    static func makeNext(
        environmentID: String,
        nowMs: Int64,
        observedMax: GoatBotHomeClaim?,
        randomID: () -> String = { UUID().uuidString }
    ) -> GoatBotHomeClaim {
        let floor = max(0, nowMs)
        let logical = observedMax.map { $0.claimedAt < Int64.max ? $0.claimedAt + 1 : Int64.max } ?? 0
        return GoatBotHomeClaim(
            environmentID: environmentID,
            claimedAt: max(floor, logical),
            claimID: randomID()
        )
    }

    var wireObject: [String: Any] {
        [
            "environmentId": environmentID,
            "claimedAt": claimedAt,
            "claimId": claimID,
        ]
    }
}

/// Per-environment host capabilities, granted phone scopes, and live `settings` / `proactive_changed`
/// state cached from `phone_hello`, `host_status`, `settings`, `providers`, and `fleet` frames
/// for `LiveGoatCoreClient`'s `GoatCoreBotSettingsCalling` implementation.
final class LiveGoatCoreClientBotSettingsStore: @unchecked Sendable {
    struct EnvironmentSnapshot: Sendable {
        var phoneHelloReceived = false
        var scopes: Set<String>?
        var hostStatusReceived = false
        var settingsReceived = false
        var botChannels = false
        var slackChannel = false
        var botModelPolicy = false
        var helloBotModelPolicy = false
        var hostMemory = false
        var goatBotHomeCapability = false
        var channelLedgerSupported = false
        var poolBrainSupported = false
        var poolBrainPrimarySetNodeID: String?
        var poolBrainPrimaryNodeID: String?
        var poolBrainAnsweringNodeID: String?
        var goatBotHomeClaim: GoatBotHomeClaim?
        var settingsReadIssuePresent = false
        var goatBotAlerts: SettingsBotAlertChoice = .needsYou
        var proactiveSettings: SettingsBotProactiveSettings?
        var proactiveDiscordConfigured: Bool?
        var fleetHomeNodeID: String?
        var modelChoices: [SettingsBotModelChoice] = []

        var supportsBotModelPolicy: Bool {
            botModelPolicy || helloBotModelPolicy
        }

        /// True only when the host explicitly advertises `goatBotHome` capability or `host_status.poolBrain`.
        var supportsHome: Bool {
            goatBotHomeCapability || poolBrainSupported
        }

        var supportsBot: Bool {
            channelLedgerSupported || poolBrainSupported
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
    private var observedMaxHomeClaim: GoatBotHomeClaim?
    private var hostStatusWaitersByEnv: [String: [UUID: CheckedContinuation<Bool, Never>]] = [:]

    func clearEnvironment(_ environmentID: String) {
        let waiters: [CheckedContinuation<Bool, Never>] = lock.withLock {
            _ = byEnv.removeValue(forKey: environmentID)
            return hostStatusWaitersByEnv.removeValue(forKey: environmentID).map { Array($0.values) } ?? []
        }
        for waiter in waiters {
            waiter.resume(returning: false)
        }
    }

    func cancelHostStatusWaiters(for environmentID: String) {
        let waiters: [CheckedContinuation<Bool, Never>] = lock.withLock {
            hostStatusWaitersByEnv.removeValue(forKey: environmentID).map { Array($0.values) } ?? []
        }
        for waiter in waiters {
            waiter.resume(returning: false)
        }
    }

    func cancelAllHostStatusWaiters() {
        let waiters: [CheckedContinuation<Bool, Never>] = lock.withLock {
            let all = hostStatusWaitersByEnv.values.flatMap(\.values)
            hostStatusWaitersByEnv.removeAll()
            return all
        }
        for waiter in waiters {
            waiter.resume(returning: false)
        }
    }

    /// Awaits `host_status` for `environmentID` up to `timeoutNanoseconds`.
    /// Resumes immediately when `host_status` arrives, on disconnect, on cancellation, or on timeout.
    func waitForHostStatus(environmentID: String, timeoutNanoseconds: UInt64) async -> Bool {
        if lock.withLock({ byEnv[environmentID]?.hostStatusReceived == true }) {
            return true
        }
        guard timeoutNanoseconds > 0 else { return false }

        let waiterID = UUID()
        let timeoutTask = Task<Void, Never> { [weak self] in
            do {
                try await Task.sleep(nanoseconds: timeoutNanoseconds)
            } catch {
                return
            }
            self?.finishHostStatusWaiter(environmentID: environmentID, waiterID: waiterID, result: false)
        }
        defer { timeoutTask.cancel() }

        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                let alreadyReceived = lock.withLock { () -> Bool in
                    if byEnv[environmentID]?.hostStatusReceived == true {
                        return true
                    }
                    var envWaiters = hostStatusWaitersByEnv[environmentID] ?? [:]
                    envWaiters[waiterID] = continuation
                    hostStatusWaitersByEnv[environmentID] = envWaiters
                    return false
                }
                if alreadyReceived {
                    continuation.resume(returning: true)
                } else if Task.isCancelled {
                    finishHostStatusWaiter(environmentID: environmentID, waiterID: waiterID, result: false)
                }
            }
        } onCancel: { [weak self] in
            self?.finishHostStatusWaiter(environmentID: environmentID, waiterID: waiterID, result: false)
        }
    }

    private func finishHostStatusWaiter(environmentID: String, waiterID: UUID, result: Bool) {
        let continuation: CheckedContinuation<Bool, Never>? = lock.withLock {
            guard var envWaiters = hostStatusWaitersByEnv[environmentID],
                  let removed = envWaiters.removeValue(forKey: waiterID) else {
                return nil
            }
            if envWaiters.isEmpty {
                hostStatusWaitersByEnv.removeValue(forKey: environmentID)
            } else {
                hostStatusWaitersByEnv[environmentID] = envWaiters
            }
            return removed
        }
        continuation?.resume(returning: result)
    }

    func snapshot(for environmentID: String) -> EnvironmentSnapshot {
        lock.withLock { byEnv[environmentID] ?? EnvironmentSnapshot() }
    }

    func currentObservedMaxHomeClaim() -> GoatBotHomeClaim? {
        lock.withLock { observedMaxHomeClaim }
    }

    func recordObservedHomeClaim(_ claim: GoatBotHomeClaim) {
        lock.withLock {
            if let existing = observedMaxHomeClaim {
                if GoatBotHomeClaim.compare(claim, existing) > 0 {
                    observedMaxHomeClaim = claim
                }
            } else {
                observedMaxHomeClaim = claim
            }
        }
    }

    func updateHostReportedGoatBotHomeClaim(environmentID: String, claim: GoatBotHomeClaim?) {
        lock.withLock {
            var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
            entry.settingsReceived = true
            entry.goatBotHomeClaim = claim
            byEnv[environmentID] = entry
            if let claim {
                if let existing = observedMaxHomeClaim {
                    if GoatBotHomeClaim.compare(claim, existing) > 0 {
                        observedMaxHomeClaim = claim
                    }
                } else {
                    observedMaxHomeClaim = claim
                }
            }
        }
    }

    func updateHostReportedPoolPrimary(environmentIDs: [String], primarySet: String?) {
        lock.withLock {
            for envID in environmentIDs {
                var entry = byEnv[envID] ?? EnvironmentSnapshot()
                entry.poolBrainPrimarySetNodeID = primarySet
                if let primarySet {
                    entry.poolBrainPrimaryNodeID = primarySet
                }
                byEnv[envID] = entry
            }
        }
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
            let capsRaw: Any? = helloObj?["capabilities"] ?? root["capabilities"]
            let parsedCaps = Self.parseHelloCapabilities(capsRaw)
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.phoneHelloReceived = true
                entry.scopes = parsedScopes
                entry.hostMemory = parsedCaps.hostMemory
                entry.helloBotModelPolicy = parsedCaps.botModelPolicy
                entry.goatBotHomeCapability = parsedCaps.goatBotHome
                entry.channelLedgerSupported = parsedCaps.channelLedger
                byEnv[environmentID] = entry
            }
            return false

        case "host_status":
            let botChannels = (root["botChannels"] as? Bool) ?? false
            let slackChannel = (root["slackChannel"] as? Bool) ?? false
            let botModelPolicy = (root["botModelPolicy"] as? Bool) ?? false
            let poolObj = root["poolBrain"] as? [String: Any]
            let poolBrainSupported = poolObj != nil
            let poolBrainPrimarySetNodeID = Self.parseNodeID(poolObj?["primarySet"])
            let poolBrainPrimaryNodeID = Self.parseNodeID(poolObj?["primary"])
            let poolBrainAnsweringNodeID = Self.parseNodeID(poolObj?["answering"])
            let waiters: [CheckedContinuation<Bool, Never>] = lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.hostStatusReceived = true
                entry.botChannels = botChannels
                entry.slackChannel = slackChannel
                entry.botModelPolicy = botModelPolicy
                entry.poolBrainSupported = poolBrainSupported
                entry.poolBrainPrimarySetNodeID = poolBrainPrimarySetNodeID
                entry.poolBrainPrimaryNodeID = poolBrainPrimaryNodeID
                entry.poolBrainAnsweringNodeID = poolBrainAnsweringNodeID
                byEnv[environmentID] = entry
                return hostStatusWaitersByEnv.removeValue(forKey: environmentID).map { Array($0.values) } ?? []
            }
            for waiter in waiters {
                waiter.resume(returning: true)
            }
            return true

        case "settings":
            // Only apply local-host settings frames (remote forwarded settings carry non-null `machine`).
            if let machine = root["machine"], !(machine is NSNull) { return false }
            let settingsObj = root["settings"] as? [String: Any]
            let hasReadIssue = root["settingsReadIssue"].map { !($0 is NSNull) } ?? false
            let parsedAlerts = (settingsObj?["goatBotAlerts"] as? String).flatMap(SettingsBotAlertChoice.init(rawValue:))
            let parsedProactive = (settingsObj?["proactiveBot"] as? [String: Any]).map(Self.parseProactiveSettings)
            let parsedHomeClaim = Self.parseGoatBotHomeClaim(settingsObj?["goatBotHome"])
            lock.withLock {
                var entry = byEnv[environmentID] ?? EnvironmentSnapshot()
                entry.settingsReceived = true
                entry.settingsReadIssuePresent = hasReadIssue
                if let parsedAlerts { entry.goatBotAlerts = parsedAlerts }
                if let parsedProactive { entry.proactiveSettings = parsedProactive }
                if settingsObj != nil {
                    entry.goatBotHomeClaim = parsedHomeClaim
                }
                if let parsedHomeClaim {
                    if let existing = observedMaxHomeClaim {
                        if GoatBotHomeClaim.compare(parsedHomeClaim, existing) > 0 {
                            observedMaxHomeClaim = parsedHomeClaim
                        }
                    } else {
                        observedMaxHomeClaim = parsedHomeClaim
                    }
                }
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

    private struct ParsedHelloCapabilities {
        let hostMemory: Bool
        let botModelPolicy: Bool
        let goatBotHome: Bool
        let channelLedger: Bool
    }

    private static func parseHelloCapabilities(_ raw: Any?) -> ParsedHelloCapabilities {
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
