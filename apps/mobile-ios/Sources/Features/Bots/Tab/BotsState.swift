import Foundation

public enum BotQuickLaunchState: Sendable, Equatable {
    case idle
    case launching
    case launched(ThreadSummary)
    case failed(String)
}

/// Roster split shared with RN rosterSections (apps/mobile/modules/goat-bot-roster/src/layout.ts:31-58).
public enum BotRosterKind: String, Sendable, Equatable {
    case main
    case member
}

public struct BotRosterEntry: Sendable, Equatable, Identifiable {
    public let id: String
    public let kind: BotRosterKind
    public let machineID: String

    public init(id: String, kind: BotRosterKind, machineID: String = "") {
        self.id = id
        self.kind = kind
        self.machineID = machineID
    }

    /// True when this roster entry refers to `bot` on its owning machine.
    public func matches(_ bot: BotRosterItem) -> Bool {
        if !machineID.isEmpty && bot.machineID != machineID {
            return false
        }
        if id == bot.id {
            return true
        }
        if let scoped = HostScopedThreadID.parse(id) {
            return scoped.environmentID == bot.machineID && scoped.threadID == bot.id
        }
        return false
    }

    /// Deduplicates by `(machineID, bot.id)` so distinct machines sharing raw bot IDs (e.g. `"goat"` or
    /// `"reviewer"`) never overwrite or drop each other. Single-occurrence raw IDs stay unscoped for
    /// pin-store compatibility; colliding raw IDs across machines use canonical `machineID::botID` keys.
    public static func entries(from bots: [BotRosterItem]) -> [BotRosterEntry] {
        var seenCanonical: Set<String> = []
        let unique = bots.filter { bot in
            let key = "\(bot.machineID)::\(bot.id)"
            return seenCanonical.insert(key).inserted
        }
        guard let mainBot = unique.first(where: { $0.id == "bot-main" }) ?? unique.first else {
            return []
        }
        let mainCanonicalKey = "\(mainBot.machineID)::\(mainBot.id)"
        var rawIDCounts: [String: Int] = [:]
        rawIDCounts.reserveCapacity(unique.count)
        for bot in unique {
            rawIDCounts[bot.id, default: 0] += 1
        }
        return unique.map { bot in
            let canonicalKey = "\(bot.machineID)::\(bot.id)"
            let entryID: String
            if (rawIDCounts[bot.id] ?? 0) > 1,
               !bot.machineID.isEmpty,
               HostScopedThreadID.parse(bot.id) == nil {
                entryID = HostScopedThreadID.format(environmentID: bot.machineID, threadID: bot.id)
            } else {
                entryID = bot.id
            }
            return BotRosterEntry(
                id: entryID,
                kind: canonicalKey == mainCanonicalKey ? .main : .member,
                machineID: bot.machineID
            )
        }
    }
}

public struct BotRosterSections: Sendable, Equatable {
    public static let maxPinnedBots = 6
    public static let defaultPinnedBots = 3
    public static let collapsedUnpinnedBots = 6

    public let defaultPinnedIds: [String]
    public let pinned: [BotRosterEntry]
    public let unpinned: [BotRosterEntry]
    public let visibleUnpinned: [BotRosterEntry]
    public let hiddenCount: Int
    public let canPinMore: Bool
    public let collapsible: Bool
    /// Hidden member bots folded behind the `"Hidden bots (N)"` toggle (RN `MobileBotRosterView.tsx:270-296`).
    public let hidden: [BotRosterEntry]

    public init(
        defaultPinnedIds: [String],
        pinned: [BotRosterEntry],
        unpinned: [BotRosterEntry],
        visibleUnpinned: [BotRosterEntry],
        hiddenCount: Int,
        canPinMore: Bool,
        collapsible: Bool,
        hidden: [BotRosterEntry] = []
    ) {
        self.defaultPinnedIds = defaultPinnedIds
        self.pinned = pinned
        self.unpinned = unpinned
        self.visibleUnpinned = visibleUnpinned
        self.hiddenCount = hiddenCount
        self.canPinMore = canPinMore
        self.collapsible = collapsible
        self.hidden = hidden
    }

    public static func resolve(
        entries: [BotRosterEntry],
        customPinnedIds: [String]?,
        showAll: Bool,
        hiddenIDs: Set<String> = []
    ) -> BotRosterSections {
        let hidden = entries.filter { $0.kind == .member && hiddenIDs.contains($0.id) }
        let hiddenSet = Set(hidden.map(\.id))
        let visibleEntries = entries.filter { !hiddenSet.contains($0.id) }
        let defaultPinnedIds = visibleEntries.prefix(min(defaultPinnedBots, visibleEntries.count)).map(\.id)
        let active = Set(customPinnedIds ?? defaultPinnedIds)
        let matched = visibleEntries.filter { $0.kind == .main || active.contains($0.id) }
        let pinned = Array(
            (matched.filter { $0.kind == .main } + matched.filter { $0.kind != .main })
                .prefix(maxPinnedBots)
        )
        let pinnedIDs = Set(pinned.map(\.id))
        let unpinned = visibleEntries.filter { !pinnedIDs.contains($0.id) }
        let visibleUnpinned = showAll ? unpinned : Array(unpinned.prefix(collapsedUnpinnedBots))
        return BotRosterSections(
            defaultPinnedIds: defaultPinnedIds,
            pinned: pinned,
            unpinned: unpinned,
            visibleUnpinned: visibleUnpinned,
            hiddenCount: max(0, unpinned.count - visibleUnpinned.count),
            canPinMore: pinned.count < maxPinnedBots,
            collapsible: unpinned.count > collapsedUnpinnedBots,
            hidden: hidden
        )
    }
}

public struct BotsBodyInput: Sendable, Equatable {
    public enum Phase: Sendable, Equatable {
        case idle
        case loading
        case loaded
        case failed(String)
    }

    public var phase: Phase
    public var hasSnapshot: Bool
    public var machineCount: Int
    public var onlineCount: Int
    public var activeMachineName: String?
    public var activeMachineOnline: Bool
    public var retryPossible: Bool
    public var botsCount: Int
    public var isBotsSyncing: Bool

    public init(
        phase: Phase,
        hasSnapshot: Bool = false,
        machineCount: Int = 0,
        onlineCount: Int = 0,
        activeMachineName: String? = nil,
        activeMachineOnline: Bool = false,
        retryPossible: Bool = false,
        botsCount: Int = 0,
        isBotsSyncing: Bool = false
    ) {
        self.phase = phase
        self.hasSnapshot = hasSnapshot
        self.machineCount = machineCount
        self.onlineCount = onlineCount
        self.activeMachineName = activeMachineName
        self.activeMachineOnline = activeMachineOnline
        self.retryPossible = retryPossible
        self.botsCount = botsCount
        self.isBotsSyncing = isBotsSyncing
    }
}

public struct BotsRecoveryControl: Sendable, Equatable {
    public enum Kind: Sendable, Equatable {
        case retry
        case manageMachines
    }

    public let label: String
    public let kind: Kind
    public let delaySeconds: Int

    public init(label: String, kind: Kind, delaySeconds: Int) {
        self.label = label
        self.kind = kind
        self.delaySeconds = delaySeconds
    }
}

public struct BotsPendingBody: Sendable, Equatable {
    public let facePlaceholders: Int
    public let rowPlaceholders: Int
    public let showsMorePlaceholder: Bool
    public let syncingLine: String
    public let recovery: BotsRecoveryControl?

    public init(
        facePlaceholders: Int,
        rowPlaceholders: Int,
        showsMorePlaceholder: Bool,
        syncingLine: String,
        recovery: BotsRecoveryControl?
    ) {
        self.facePlaceholders = facePlaceholders
        self.rowPlaceholders = rowPlaceholders
        self.showsMorePlaceholder = showsMorePlaceholder
        self.syncingLine = syncingLine
        self.recovery = recovery
    }
}

public struct BotsConnectionStrip: Sendable, Equatable {
    public let title: String
    public let message: String
    public let symbolName: String
    public let recovery: BotsRecoveryControl

    public init(title: String, message: String, symbolName: String, recovery: BotsRecoveryControl) {
        self.title = title
        self.message = message
        self.symbolName = symbolName
        self.recovery = recovery
    }
}

/// Body selection (BotsTabScreen.tsx:415-447 and 784-952).
public enum BotsBodyState: Sendable, Equatable {
    case pending(BotsPendingBody)
    case pairCard
    case roster(strip: BotsConnectionStrip?)

    public static let syncingLine = "Syncing your bots and recent activity."
    public static let offlineBody = "Check that GOAT Desktop is awake and reachable, or open Machines to inspect connection status."

    public static func localizedSyncingLine(locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.syncingBots(locale)
    }

    public static func localizedRecoveryLabel(_ recovery: BotsRecoveryControl, locale: Locale = GoatL10n.activeLocale) -> String {
        switch recovery.kind {
        case .retry:
            return BotL10n.tryAgain(locale)
        case .manageMachines:
            return BotL10n.manageMachines(locale)
        }
    }

    public static func localizedOfflineBody(locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.offlineBody(locale)
    }

    public static func resolve(_ input: BotsBodyInput, locale: Locale = GoatL10n.activeLocale) -> BotsBodyState {
        let waiting = !input.hasSnapshot && (input.phase == .idle || input.phase == .loading)
        if waiting {
            return .pending(pendingBody(for: input, locale: locale))
        }
        if input.machineCount == 0 {
            return .pairCard
        }
        let strip = connectionStrip(for: input, locale: locale)
        if input.botsCount == 0 && input.isBotsSyncing && strip == nil && input.onlineCount > 0 {
            return .pending(pendingBody(for: input, locale: locale))
        }
        return .roster(strip: strip)
    }

    private static func pendingBody(for input: BotsBodyInput, locale: Locale) -> BotsPendingBody {
        let recovery: BotsRecoveryControl?
        if input.machineCount > 0 {
            let retry = input.retryPossible
            let immediate = retry || input.activeMachineName == nil
            recovery = BotsRecoveryControl(
                label: retry ? BotL10n.tryAgain(locale) : BotL10n.manageMachines(locale),
                kind: retry ? .retry : .manageMachines,
                delaySeconds: immediate ? 0 : 8
            )
        } else {
            recovery = nil
        }
        return BotsPendingBody(
            facePlaceholders: BotRosterSections.defaultPinnedBots,
            rowPlaceholders: 0,
            showsMorePlaceholder: false,
            syncingLine: syncingLine,
            recovery: recovery
        )
    }

    private static func connectionStrip(for input: BotsBodyInput, locale: Locale) -> BotsConnectionStrip? {
        let failed: String?
        if case .failed(let message) = input.phase {
            failed = message
        } else {
            failed = nil
        }
        let activeOffline = input.activeMachineName != nil && !input.activeMachineOnline
        guard failed != nil || activeOffline || input.onlineCount == 0 else { return nil }
        if let failed {
            return BotsConnectionStrip(
                title: input.activeMachineName ?? "GOAT Bot",
                message: failed,
                symbolName: "bolt.horizontal.circle",
                recovery: BotsRecoveryControl(label: BotL10n.tryAgain(locale), kind: .retry, delaySeconds: 0)
            )
        }
        if activeOffline, let name = input.activeMachineName {
            return BotsConnectionStrip(
                title: BotL10n.unavailableWhileOffline(name, locale),
                message: localizedOfflineBody(locale: locale),
                symbolName: "bolt.horizontal.circle",
                recovery: BotsRecoveryControl(label: BotL10n.manageMachines(locale), kind: .manageMachines, delaySeconds: 0)
            )
        }
        return BotsConnectionStrip(
            title: BotL10n.pairedMachineOffline(locale),
            message: localizedOfflineBody(locale: locale),
            symbolName: "bolt.horizontal.circle",
            recovery: BotsRecoveryControl(label: BotL10n.manageMachines(locale), kind: .manageMachines, delaySeconds: 0)
        )
    }
}

public struct BotsNewBotContext: Sendable, Equatable {
    public var loadingCatalog: Bool
    public var hasMachine: Bool
    public var syncing: Bool
    public var activeMachineID: String?
    public var activeMachineName: String?
    public var activeMachineOnline: Bool

    public init(
        loadingCatalog: Bool = false,
        hasMachine: Bool = false,
        syncing: Bool = false,
        activeMachineID: String? = nil,
        activeMachineName: String? = nil,
        activeMachineOnline: Bool = false
    ) {
        self.loadingCatalog = loadingCatalog
        self.hasMachine = hasMachine
        self.syncing = syncing
        self.activeMachineID = activeMachineID
        self.activeMachineName = activeMachineName
        self.activeMachineOnline = activeMachineOnline
    }
}

public enum BotsNewBotOutcome: Sendable, Equatable {
    case ignore
    case openAddEnvironment
    case alert(title: String, message: String)
    case present(machineID: String)
}

/// Plus gate (BotsTabScreen.tsx:624-649).
public enum BotsNewBotGate {
    public static func evaluate(_ context: BotsNewBotContext, locale: Locale = GoatL10n.activeLocale) -> BotsNewBotOutcome {
        let title = GoatL10n.string(.botsNew, locale: locale)
        if context.loadingCatalog {
            return .ignore
        }
        if !context.hasMachine {
            return .openAddEnvironment
        }
        if context.syncing {
            return .alert(title: title, message: BotL10n.syncingBots(locale))
        }
        guard let machineID = context.activeMachineID else {
            return .alert(title: title, message: BotL10n.unavailableUntilConnects(locale))
        }
        if !context.activeMachineOnline {
            let computer = context.activeMachineName.flatMap { $0.isEmpty ? nil : $0 } ?? BotL10n.itsComputer(locale)
            return .alert(title: title, message: BotL10n.unavailableWhileOffline(computer, locale))
        }
        return .present(machineID: machineID)
    }

    /// P5A2-03: the plus shows unless its tap would need Add Environment while that route is not registered.
    public static func plusVisible(_ context: BotsNewBotContext, addEnvironmentAvailable: Bool) -> Bool {
        evaluate(context) != .openAddEnvironment || addEnvironmentAvailable
    }
}

public enum NewBotNaming {
    /// packages/goat2-client/src/shared/goatBotNames.ts:6-12.
    public static func generatedName(taken: [String]) -> String {
        let used = Set(taken)
        var number = 1
        while true {
            let name = number == 1 ? "New bot" : "New bot \(number)"
            if !used.contains(name) {
                return name
            }
            number += 1
        }
    }
}

public enum CreatedBotOpen: Sendable, Equatable {
    case goatBot(String)
    case thread(threadID: String, machineID: String)
    case none
}

/// Post-create open (BotsTabScreen.tsx:653-670). App-active, readable and route-unchanged have no native signal.
public enum NewBotCreateRouting {
    public static func open(
        tabMounted: Bool,
        activeMachineID: String?,
        openedOnMachineID: String,
        resultMachineID: String,
        botID: String,
        sessionThreadID: String?
    ) -> CreatedBotOpen {
        guard tabMounted, activeMachineID == openedOnMachineID else { return .none }
        if resultMachineID == openedOnMachineID {
            return .goatBot(botID)
        }
        guard let sessionThreadID else { return .none }
        return .thread(threadID: sessionThreadID, machineID: resultMachineID)
    }
}

@MainActor
public protocol BotsRecoveryScheduling: AnyObject {
    func schedule(afterSeconds seconds: Int, execute: @escaping @MainActor () -> Void)
    func cancel()
}

@MainActor
public final class ManualBotsRecoveryScheduler: BotsRecoveryScheduling {
    public private(set) var delays: [Int] = []
    private var pending: [() -> Void] = []

    public init() {}

    public func schedule(afterSeconds seconds: Int, execute: @escaping @MainActor () -> Void) {
        delays.append(seconds)
        if seconds == 0 {
            execute()
        } else {
            pending.append(execute)
        }
    }

    public func fire() {
        let work = pending
        pending.removeAll()
        work.forEach { $0() }
    }

    public func cancel() {
        pending.removeAll()
    }
}
