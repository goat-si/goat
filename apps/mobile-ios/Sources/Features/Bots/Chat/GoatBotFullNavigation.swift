import Foundation

/// Navigation the GOAT Bot screens hand to their host (artifact viewer, thread, URL, bot Home, Settings › Channels).
public struct GoatBotFullNavigation {
    var fileOpener: @MainActor (GoatThreadRef) -> (@MainActor @Sendable (String, Int?) -> Void)? = { _ in nil }
    public var openArtifact: @MainActor (GoatBotArtifactRef) -> Void
    public var openThread: @MainActor (String) -> Void
    public var openURL: @MainActor (URL) -> Void
    /// Shows a pull request or an issue in the app. False when it is neither, or no project here has its repository.
    public var openForgeLink: @MainActor (URL) -> Bool = { _ in false }
    /// The pin of a bot on the Bots tab. Nil hides the switch: the main bot always stays on top.
    var pinSwitch: @MainActor (GoatBotFullBot) -> BotPinSwitch? = { _ in nil }
    var setPinned: @MainActor (GoatBotFullBot, Bool) -> Void = { _, _ in }
    public var openHome: @MainActor () -> Void
    public var openChannels: @MainActor () -> Void
    /// Whether Settings › Channels can open; the Home sheet's Channels action shows only then (P7T1a-05).
    public var channelsAvailable: @MainActor () -> Bool
    /// R16-15: closes Home and pushes Settings › Scheduled tasks over the chat, so Back returns to the bot
    /// (GoatBotScreen.tsx:709-720,1042-1049).
    public var openScheduledTasks: @MainActor () -> Void
    /// Whether Settings › Scheduled tasks can open. A routine's Edit shows only then.
    public var scheduledTasksAvailable: @MainActor () -> Bool
    /// Opens Bot Settings (`SettingsGoatBot`) over the chat after dismissing Home.
    public var openBotSettings: @MainActor () -> Void
    public var botSettingsAvailable: @MainActor () -> Bool
    /// Opens Memory (`SettingsMemory`) for this bot's machine over the chat after dismissing Home.
    public var openMemory: @MainActor () -> Void
    public var memoryAvailable: @MainActor () -> Bool
    /// Opens Paired Hosts / Computers (`SettingsEnvironments`) over the chat after dismissing Home.
    public var openMachines: @MainActor () -> Void
    public var machinesAvailable: @MainActor () -> Bool
    /// Opens Pair a computer (`SettingsEnvironmentNew`) over the chat after dismissing Home.
    public var openPairMachine: @MainActor () -> Void
    public var pairMachineAvailable: @MainActor () -> Bool

    public init(
        openArtifact: @escaping @MainActor (GoatBotArtifactRef) -> Void = { _ in },
        openThread: @escaping @MainActor (String) -> Void = { _ in },
        openURL: @escaping @MainActor (URL) -> Void = { _ in },
        openHome: @escaping @MainActor () -> Void = {},
        openChannels: @escaping @MainActor () -> Void = {},
        channelsAvailable: @escaping @MainActor () -> Bool = { true },
        openScheduledTasks: @escaping @MainActor () -> Void = {},
        scheduledTasksAvailable: @escaping @MainActor () -> Bool = { false },
        openBotSettings: @escaping @MainActor () -> Void = {},
        botSettingsAvailable: @escaping @MainActor () -> Bool = { false },
        openMemory: @escaping @MainActor () -> Void = {},
        memoryAvailable: @escaping @MainActor () -> Bool = { false },
        openMachines: @escaping @MainActor () -> Void = {},
        machinesAvailable: @escaping @MainActor () -> Bool = { false },
        openPairMachine: @escaping @MainActor () -> Void = {},
        pairMachineAvailable: @escaping @MainActor () -> Bool = { false }
    ) {
        self.openArtifact = openArtifact
        self.openThread = openThread
        self.openURL = openURL
        self.openHome = openHome
        self.openChannels = openChannels
        self.channelsAvailable = channelsAvailable
        self.openScheduledTasks = openScheduledTasks
        self.scheduledTasksAvailable = scheduledTasksAvailable
        self.openBotSettings = openBotSettings
        self.botSettingsAvailable = botSettingsAvailable
        self.openMemory = openMemory
        self.memoryAvailable = memoryAvailable
        self.openMachines = openMachines
        self.machinesAvailable = machinesAvailable
        self.openPairMachine = openPairMachine
        self.pairMachineAvailable = pairMachineAvailable
    }
}

final class GoatBotViewModelTaskBox: @unchecked Sendable {
    private let lock = NSLock()
    private var tasks: [String: Task<Void, Never>] = [:]

    func set(_ key: String, _ task: Task<Void, Never>?) {
        lock.withLock {
            if let task { tasks[key] = task } else { tasks.removeValue(forKey: key) }
        }
    }

    func cancelAll() {
        let current = lock.withLock { () -> [Task<Void, Never>] in
            defer { tasks.removeAll() }
            return Array(tasks.values)
        }
        for task in current { task.cancel() }
    }
}

extension GoatBotFullViewModel {
    func selectTargetBot(from listed: [GoatBotFullBot]) -> GoatBotFullBot? {
        // A named bot never falls back to another one (GoatBotRouteScreen.tsx:266-274).
        if let id = requestedBotID {
            return listed.first { isRequested($0, id: id) }
        }
        // Neither does a named computer: while it is offline the list holds the other computers' bots only.
        if let machineID = requestedMachineID {
            return listed.first { $0.machineID == machineID && $0.isMain } ?? listed.first { $0.machineID == machineID }
        }
        return listed.first(where: \.isMain) ?? listed.first
    }

    func canonicalServiceBotID(for bot: GoatBotFullBot) -> String {
        if HostScopedThreadID.parse(bot.id) != nil { return bot.id }
        if service is ClientGoatBotFullService,
           let machineID = bot.machineID?.trimmingCharacters(in: .whitespacesAndNewlines),
           !machineID.isEmpty {
            return HostScopedThreadID.format(environmentID: machineID, threadID: bot.id)
        }
        return bot.id
    }

    func matchesSeededBot(_ candidate: GoatBotFullBot, seededBotID: String, seededMachineID: String?) -> Bool {
        if candidate.id == seededBotID { return true }
        let candidateRaw = HostScopedThreadID.rawThreadID(from: candidate.id)
        let seededRaw = HostScopedThreadID.rawThreadID(from: seededBotID)
        guard candidateRaw == seededRaw else { return false }
        let candidateEnv = HostScopedThreadID.parse(candidate.id)?.environmentID ?? candidate.machineID
        let seededEnv = HostScopedThreadID.parse(seededBotID)?.environmentID ?? seededMachineID
        return candidateEnv == seededEnv
    }

    /// The named bot on the named machine; a bot whose machine is unknown never stands in for a named machine.
    func isRequested(_ candidate: GoatBotFullBot, id: String) -> Bool {
        if let reqScoped = HostScopedThreadID.parse(id) {
            if let machine = requestedMachineID, reqScoped.environmentID != machine { return false }
            if candidate.id == id { return true }
            let candidateEnv = HostScopedThreadID.parse(candidate.id)?.environmentID ?? candidate.machineID
            return candidateEnv == reqScoped.environmentID
                && HostScopedThreadID.rawThreadID(from: candidate.id) == reqScoped.threadID
        }
        guard requestedMachineID == nil || candidate.machineID == requestedMachineID else { return false }
        if candidate.id == id { return true }
        guard let machine = requestedMachineID,
              let scoped = HostScopedThreadID.parse(candidate.id), scoped.environmentID == machine else { return false }
        return scoped.threadID == id
    }
}
