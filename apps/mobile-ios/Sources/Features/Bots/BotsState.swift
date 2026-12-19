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
