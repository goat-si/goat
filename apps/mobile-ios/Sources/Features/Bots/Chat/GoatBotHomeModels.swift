import Foundation

// Native port of shipping RN GOAT Bot types; every visible string is copied from the RN source cited beside it.

// MARK: - Channels (MobileBotChannelsRow.tsx, settings/mobileBotChannels.ts)

public enum GoatBotChannelKind: String, Sendable, CaseIterable, Hashable {
    case slack
    case discord
    case telegram

    public var label: String {
        switch self {
        case .slack: return "Slack"
        case .discord: return "Discord"
        case .telegram: return "Telegram"
        }
    }

    /// Monochrome mark drawn in place of the RN brand-coloured logo.
    public var monogram: String {
        switch self {
        case .slack: return "S"
        case .discord: return "D"
        case .telegram: return "T"
        }
    }
}

public struct GoatBotChannelConnection: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let kind: GoatBotChannelKind
    public let isConnected: Bool

    public init(id: String, kind: GoatBotChannelKind, isConnected: Bool) {
        self.id = id
        self.kind = kind
        self.isConnected = isConnected
    }
}

/// Older hosts that only know Slack (MobileBotChannelsRow.tsx:21-48).
public enum GoatBotLegacySlackStatus: Sendable, Equatable, Hashable {
    case checking
    case noComputer
    case offline
    case unsupported
    case desktopOnly
    case unreadable
    case notSetUp
    case connected
    case connecting
    case reconnecting
    case failing
    case off

    public var label: String {
        switch self {
        case .checking: return "Checking..."
        case .noComputer: return "No computer paired"
        case .offline: return "Computer offline"
        case .unsupported: return "Not available on this computer"
        case .desktopOnly: return "Set up in the desktop app"
        case .unreadable: return "Couldn't read Slack settings"
        case .notSetUp: return "Not set up"
        case .connected: return "Connected"
        case .connecting: return "Connecting"
        case .reconnecting: return "Reconnecting"
        case .failing: return "Error"
        case .off: return "Off"
        }
    }

    /// RN configured = ready and not needing setup (MobileBotChannelsRow.tsx:62).
    public var isConfigured: Bool {
        switch self {
        case .connected, .connecting, .reconnecting, .failing, .off: return true
        default: return false
        }
    }
}

public enum GoatBotChannelsState: Sendable, Equatable, Hashable {
    case checking
    case noComputer
    case offline
    case legacySlack(GoatBotLegacySlackStatus)
    case unreadable
    case ready([GoatBotChannelConnection])
}

/// RN botChannelsRowStatusText (mobileBotChannels.ts:271-302).
public func goatBotChannelsStatusText(_ state: GoatBotChannelsState) -> String {
    switch state {
    case .checking: return "Checking..."
    case .noComputer: return "No computer paired"
    case .offline: return "Computer offline"
    case .legacySlack: return "Set up in the desktop app"
    case .unreadable: return "Couldn't read channel settings"
    case .ready(let connections):
        if connections.isEmpty { return "Connect Slack, Discord, or Telegram" }
        let active = connections.filter(\.isConnected).count
        if active == 0 {
            return connections.count == 1 ? "1 channel configured" : "\(connections.count) channels configured"
        }
        return active == 1 ? "1 connected" : "\(active) connected"
    }
}

/// RN hasAny (MobileBotChannelsRow.tsx:90-92): the chip says Manage once anything is set up.
public func goatBotChannelsHasAny(_ state: GoatBotChannelsState) -> Bool {
    if case .ready(let connections) = state { return !connections.isEmpty }
    return false
}

// MARK: - Proactive briefing (MobileProactiveBriefingCard.tsx)

public enum GoatBotBriefingKind: Sendable, Equatable, Hashable {
    case morningBriefing
    case contextualNudge

    public var label: String { self == .morningBriefing ? "Morning briefing" : "Contextual nudge" }
}

public enum GoatBotBriefingTrigger: Sendable, Equatable, Hashable {
    case schedule
    case event
    case manual

    /// RN triggerLabel (MobileProactiveBriefingCard.tsx:54-58).
    public var label: String {
        switch self {
        case .schedule: return "Scheduled"
        case .event: return "Event"
        case .manual: return "Manual"
        }
    }
}

public enum GoatBotSnoozeDuration: String, Sendable, CaseIterable, Hashable {
    case oneHour = "1h"
    case fourHours = "4h"
    case tomorrowMorning = "tomorrow_morning"

    public var label: String {
        switch self {
        case .oneHour: return "1 hour"
        case .fourHours: return "4 hours"
        case .tomorrowMorning: return "Tomorrow morning"
        }
    }
}

public struct GoatBotBriefingItem: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { causeKey }
    public let causeKey: String
    public let sourceLabel: String
    public let title: String
    public let summary: String
    public let whySurfaced: String
    public let threadID: String?
    public let externalURL: URL?
    /// What Mute silences (host `muteSourceId`). Items of one briefing can share it.
    public let muteSourceID: String?

    public init(
        causeKey: String,
        sourceLabel: String,
        title: String,
        summary: String,
        whySurfaced: String,
        threadID: String? = nil,
        externalURL: URL? = nil,
        muteSourceID: String? = nil
    ) {
        self.causeKey = causeKey
        self.sourceLabel = sourceLabel
        self.title = title
        self.summary = summary
        self.whySurfaced = whySurfaced
        self.threadID = threadID
        self.externalURL = externalURL
        self.muteSourceID = muteSourceID
    }
}

public struct GoatBotBriefing: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let kind: GoatBotBriefingKind
    public let title: String
    public let summary: String
    public let items: [GoatBotBriefingItem]
    public let trigger: GoatBotBriefingTrigger
    public let sourcesScanned: [String]
    public let incompleteSources: [String]

    public init(
        id: String,
        kind: GoatBotBriefingKind,
        title: String,
        summary: String,
        items: [GoatBotBriefingItem],
        trigger: GoatBotBriefingTrigger,
        sourcesScanned: [String] = [],
        incompleteSources: [String] = []
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.summary = summary
        self.items = items
        self.trigger = trigger
        self.sourcesScanned = sourcesScanned
        self.incompleteSources = incompleteSources
    }

    /// RN shows three items until "Show {count} more" (MobileProactiveBriefingCard.tsx:98-99).
    public static let collapsedItemCount = 3
}

// MARK: - Live status (mobileBotLiveStatus.ts, MobileBotLiveStatusFooter.tsx)

public enum GoatBotLivePhase: Sendable, Equatable, Hashable {
    case thinking
    case working
    case wrappingUp

    public var label: String {
        switch self {
        case .thinking: return "Thinking"
        case .working: return "Working"
        case .wrappingUp: return "Wrapping up"
        }
    }

    public func localizedLabel(locale: Locale) -> String {
        switch self {
        case .thinking: BotL10n.thinking(locale)
        case .working: BotL10n.working(locale)
        case .wrappingUp: BotL10n.wrappingUp(locale)
        }
    }
}

/// Running background work item spawned by a bot (RN `MobileBotActiveWork`, `mobileBotLiveStatus.ts:27-33`).
public struct GoatBotActiveWorkItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let title: String
    public let threadID: String?
    public let machineID: String?

    public init(id: String, title: String, threadID: String? = nil, machineID: String? = nil) {
        self.id = id
        self.title = title
        self.threadID = threadID
        self.machineID = machineID
    }

    public var isSlack: Bool {
        guard let threadID else { return false }
        return HostScopedThreadID.rawThreadID(from: threadID).hasPrefix("thr_slack_")
    }
}
