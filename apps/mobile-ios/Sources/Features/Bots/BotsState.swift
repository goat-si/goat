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

    public init(id: String, kind: BotRosterKind) {
        self.id = id
        self.kind = kind
    }

    /// Native BotRosterItem has no role field. bot-main is main, otherwise the first entry is.
    /// RN BotsTabScreen.tsx:509-511.
    public static func entries(from bots: [BotRosterItem]) -> [BotRosterEntry] {
        var seen: Set<String> = []
        let unique = bots.filter { seen.insert($0.id).inserted }
        guard let mainID = bots.first(where: { $0.id == "bot-main" })?.id ?? bots.first?.id else {
            return []
        }
        return unique.map { BotRosterEntry(id: $0.id, kind: $0.id == mainID ? .main : .member) }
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

    public init(
        defaultPinnedIds: [String],
        pinned: [BotRosterEntry],
        unpinned: [BotRosterEntry],
        visibleUnpinned: [BotRosterEntry],
        hiddenCount: Int,
        canPinMore: Bool,
        collapsible: Bool
    ) {
        self.defaultPinnedIds = defaultPinnedIds
        self.pinned = pinned
        self.unpinned = unpinned
        self.visibleUnpinned = visibleUnpinned
        self.hiddenCount = hiddenCount
        self.canPinMore = canPinMore
        self.collapsible = collapsible
    }

    public static func resolve(
        entries: [BotRosterEntry],
        customPinnedIds: [String]?,
        showAll: Bool
    ) -> BotRosterSections {
        let defaultPinnedIds = entries.prefix(min(defaultPinnedBots, entries.count)).map(\.id)
        let active = Set(customPinnedIds ?? defaultPinnedIds)
        let matched = entries.filter { $0.kind == .main || active.contains($0.id) }
        let pinned = Array(
            (matched.filter { $0.kind == .main } + matched.filter { $0.kind != .main })
                .prefix(maxPinnedBots)
        )
        let pinnedIDs = Set(pinned.map(\.id))
        let unpinned = entries.filter { !pinnedIDs.contains($0.id) }
        let visibleUnpinned = showAll ? unpinned : Array(unpinned.prefix(collapsedUnpinnedBots))
        return BotRosterSections(
            defaultPinnedIds: defaultPinnedIds,
            pinned: pinned,
            unpinned: unpinned,
            visibleUnpinned: visibleUnpinned,
            hiddenCount: max(0, unpinned.count - visibleUnpinned.count),
            canPinMore: pinned.count < maxPinnedBots,
            collapsible: unpinned.count > collapsedUnpinnedBots
        )
    }
}

/// Status line (BotsTabScreen.rosterStatus.ts:109-124) with the audit native mapping.
public struct BotStatusLine: Sendable, Equatable {
    public let needsYou: Bool
    public let working: Bool
    public let subtitle: String

    public init(needsYou: Bool, working: Bool, subtitle: String) {
        self.needsYou = needsYou
        self.working = working
        self.subtitle = subtitle
    }

    public static func resolve(_ bot: BotRosterItem, isMain: Bool) -> BotStatusLine {
        let needsYou = bot.activityState == .needsAttention || bot.needsYou
        let working = !needsYou && bot.activityState == .working
        let subtitle: String
        if bot.activityState == .needsAttention {
            subtitle = "Needs you · \(bot.machineName)"
        } else if bot.needsYou {
            // RN counts the asks the bot owns ("{n} items need you", rosterStatus.ts:115-117); the roster item
            // carries no owned-ask count (unreadCount is unread messages), so the waiting line is used.
            subtitle = "Needs you · \(bot.machineName)"
        } else if bot.activityState == .working {
            subtitle = "Working · \(bot.machineName)"
        } else if isMain {
            subtitle = "Main assistant"
        } else {
            let purpose = bot.roleSummary.trimmingCharacters(in: .whitespacesAndNewlines)
            subtitle = purpose.isEmpty ? "Member bot" : purpose
        }
        return BotStatusLine(needsYou: needsYou, working: working, subtitle: subtitle)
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

    public init(
        phase: Phase,
        hasSnapshot: Bool = false,
        machineCount: Int = 0,
        onlineCount: Int = 0,
        activeMachineName: String? = nil,
        activeMachineOnline: Bool = false,
        retryPossible: Bool = false
    ) {
        self.phase = phase
        self.hasSnapshot = hasSnapshot
        self.machineCount = machineCount
        self.onlineCount = onlineCount
        self.activeMachineName = activeMachineName
        self.activeMachineOnline = activeMachineOnline
        self.retryPossible = retryPossible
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

    public static func resolve(_ input: BotsBodyInput) -> BotsBodyState {
        let waiting = !input.hasSnapshot && (input.phase == .idle || input.phase == .loading)
        if waiting {
            return .pending(pendingBody(for: input))
        }
        if input.machineCount == 0 {
            return .pairCard
        }
        return .roster(strip: connectionStrip(for: input))
    }

    private static func pendingBody(for input: BotsBodyInput) -> BotsPendingBody {
        let recovery: BotsRecoveryControl?
        if input.machineCount > 0 {
            let retry = input.retryPossible
            let immediate = retry || input.activeMachineName == nil
            recovery = BotsRecoveryControl(
                label: retry ? "Try again" : "Manage machines",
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

    private static func connectionStrip(for input: BotsBodyInput) -> BotsConnectionStrip? {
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
                recovery: BotsRecoveryControl(label: "Try again", kind: .retry, delaySeconds: 0)
            )
        }
        if activeOffline, let name = input.activeMachineName {
            return BotsConnectionStrip(
                title: "Unavailable while \(name) is offline",
                message: offlineBody,
                symbolName: "bolt.horizontal.circle",
                recovery: BotsRecoveryControl(label: "Manage machines", kind: .manageMachines, delaySeconds: 0)
            )
        }
        return BotsConnectionStrip(
            title: "Paired machine is offline",
            message: offlineBody,
            symbolName: "bolt.horizontal.circle",
            recovery: BotsRecoveryControl(label: "Manage machines", kind: .manageMachines, delaySeconds: 0)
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
    public static func evaluate(_ context: BotsNewBotContext) -> BotsNewBotOutcome {
        if context.loadingCatalog {
            return .ignore
        }
        if !context.hasMachine {
            return .openAddEnvironment
        }
        if context.syncing {
            return .alert(title: "New bot", message: "Syncing your bots and recent activity.")
        }
        guard let machineID = context.activeMachineID else {
            return .alert(title: "New bot", message: "Unavailable until a computer with GOAT Bot connects")
        }
        if !context.activeMachineOnline {
            let computer = context.activeMachineName?.isEmpty == false ? context.activeMachineName! : "its computer"
            return .alert(title: "New bot", message: "Unavailable while \(computer) is offline")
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
