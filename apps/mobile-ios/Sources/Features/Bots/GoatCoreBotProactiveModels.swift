import Foundation

// RN: proactiveClient.ts:32-57,86-95; MobileProactiveBotSection.tsx:66-117.
public struct SettingsBotProactiveSources: Equatable, Sendable {
    public var threadsEnabled: Bool
    public var githubEnabled: Bool
    public var slackEnabled: Bool
    public var slackChannelIDs: [String]
    public var discordEnabled: Bool
    public var discordChannelIDs: [String]
    public init(threadsEnabled: Bool, githubEnabled: Bool, slackEnabled: Bool, slackChannelIDs: [String], discordEnabled: Bool, discordChannelIDs: [String]) {
        self.threadsEnabled = threadsEnabled; self.githubEnabled = githubEnabled; self.slackEnabled = slackEnabled
        self.slackChannelIDs = slackChannelIDs; self.discordEnabled = discordEnabled; self.discordChannelIDs = discordChannelIDs
    }
}

public struct SettingsBotProactiveSettings: Equatable, Sendable {
    public var enabled: Bool
    public var proactivityLevel: String
    public var morningBriefingEnabled: Bool
    public var morningBriefingTime: String
    public var morningBriefingWeekdays: [Int]
    public var timezone: String?
    public var contextualNudgesEnabled: Bool
    public var paused: Bool
    public var pausedUntilMS: Int64?
    public var sources: SettingsBotProactiveSources
    public var mutedRepos: [String]
    public var mutedChannels: [String]
    public var mutedProjects: [String]
    public var dailyTokenBudget: Int
    public var nudgeCooldownMinutes: Int
    /// Where the host shows briefings. There is no control for it here, so it is kept as received; nil when the host left it out.
    public var deliveryMode: String?
    public init(enabled: Bool, proactivityLevel: String, morningBriefingEnabled: Bool, morningBriefingTime: String,
                morningBriefingWeekdays: [Int], timezone: String?, contextualNudgesEnabled: Bool, paused: Bool,
                pausedUntilMS: Int64?, sources: SettingsBotProactiveSources, mutedRepos: [String], mutedChannels: [String],
                mutedProjects: [String], dailyTokenBudget: Int, nudgeCooldownMinutes: Int, deliveryMode: String? = nil) {
        self.deliveryMode = deliveryMode
        self.enabled = enabled; self.proactivityLevel = proactivityLevel; self.morningBriefingEnabled = morningBriefingEnabled
        self.morningBriefingTime = morningBriefingTime; self.morningBriefingWeekdays = morningBriefingWeekdays
        self.timezone = timezone; self.contextualNudgesEnabled = contextualNudgesEnabled; self.paused = paused
        self.pausedUntilMS = pausedUntilMS; self.sources = sources; self.mutedRepos = mutedRepos; self.mutedChannels = mutedChannels
        self.mutedProjects = mutedProjects; self.dailyTokenBudget = dailyTokenBudget; self.nudgeCooldownMinutes = nudgeCooldownMinutes
    }
}

public struct SettingsBotProactiveAudit: Identifiable, Equatable, Sendable {
    public let id: Int
    public let outcome: String
    public let tokenCost: Int
    public let detail: String
    public init(id: Int, outcome: String, tokenCost: Int, detail: String) {
        self.id = id; self.outcome = outcome; self.tokenCost = tokenCost; self.detail = detail
    }
}

public struct SettingsBotProactiveWorkMachine: Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let online: Bool
    public init(id: String, label: String, online: Bool) {
        self.id = id; self.label = label; self.online = online
    }
}

public struct SettingsBotProactiveSnapshot: Equatable, Sendable {
    public let environmentID: String
    public let computer: String
    public let connected: Bool
    public let canWrite: Bool
    public let canOperate: Bool
    public let discordTokenConfigured: Bool
    public let settings: SettingsBotProactiveSettings
    public let audit: [SettingsBotProactiveAudit]
    public let supportsWorkMachines: Bool
    public let workMachineID: String?
    public let workMachines: [SettingsBotProactiveWorkMachine]
    /// False when the computer's settings have not arrived; `settings` then holds defaults that must not be shown or saved.
    public let settingsLoaded: Bool
    public init(environmentID: String, computer: String, connected: Bool, canWrite: Bool, canOperate: Bool,
                discordTokenConfigured: Bool, settings: SettingsBotProactiveSettings, audit: [SettingsBotProactiveAudit],
                settingsLoaded: Bool = true, supportsWorkMachines: Bool = false, workMachineID: String? = nil,
                workMachines: [SettingsBotProactiveWorkMachine] = []) {
        self.settingsLoaded = settingsLoaded
        self.environmentID = environmentID; self.computer = computer; self.connected = connected; self.canWrite = canWrite
        self.canOperate = canOperate; self.discordTokenConfigured = discordTokenConfigured; self.settings = settings; self.audit = audit
        self.supportsWorkMachines = supportsWorkMachines; self.workMachineID = workMachineID; self.workMachines = workMachines
    }
    var removedWorkMachineID: String? { workMachineID.flatMap { id in workMachines.contains { $0.id == id } ? nil : id } }
    func replacing(settings: SettingsBotProactiveSettings) -> Self {
        .init(environmentID: environmentID, computer: computer, connected: connected, canWrite: canWrite, canOperate: canOperate,
              discordTokenConfigured: discordTokenConfigured, settings: settings, audit: audit, settingsLoaded: settingsLoaded,
              supportsWorkMachines: supportsWorkMachines, workMachineID: workMachineID, workMachines: workMachines)
    }
}
