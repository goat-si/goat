import Foundation

public enum BotQuickLaunchState: Sendable, Equatable {
    case idle
    case launching
    case launched(ThreadSummary)
    case failed(String)
}

public struct BotsFilterState: Sendable, Equatable {
    public var searchQuery: String
    public var ownedAgentsOnly: Bool

    public init(searchQuery: String = "", ownedAgentsOnly: Bool = false) {
        self.searchQuery = searchQuery
        self.ownedAgentsOnly = ownedAgentsOnly
    }
}

public enum BotsPrimaryHeaderAction: Sendable, Equatable {
    case quickLaunch(BotRosterItem)
    case pairMachine
}

/// Pure presentation contract for bot row activity badges (`PHIL-02` Default Is Silent, `PHIL-03` Tactile Monochrome).
public struct BotActivityPresentation: Sendable, Equatable {
    public enum Tone: Sendable, Equatable {
        case neutral
        case attention
        case danger
    }

    public let label: String
    public let tone: Tone

    public init(label: String, tone: Tone) {
        self.label = label
        self.tone = tone
    }

    /// Returns `nil` for `.idle` so default/resting bots stay silent without redundant status badges.
    public static func presentation(for state: BotActivityState) -> BotActivityPresentation? {
        switch state {
        case .working:
            return BotActivityPresentation(label: "Working", tone: .neutral)
        case .needsAttention:
            return BotActivityPresentation(label: "Needs you", tone: .attention)
        case .idle:
            return nil
        case .offline:
            return BotActivityPresentation(label: "Offline", tone: .danger)
        }
    }

    /// Suppresses redundant default `"OK"` / `"Success"` routine outcome pills (`PHIL-02`).
    public static func shouldDisplayScheduleOutcome(_ outcomeLabel: String) -> Bool {
        let normalized = outcomeLabel.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !normalized.isEmpty else { return false }
        return normalized != "ok" && normalized != "success"
    }
}
