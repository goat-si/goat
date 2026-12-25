import Foundation

/// What the thread's card says about its current turn. The host keeps a pending Stop and a wait on the provider in memory and
/// sends them only with a live card (`crates/goat2-contracts/src/card.rs`, `RunStopState`, `ProviderWait`).
public struct ThreadTurnControlState: Sendable, Equatable {
    public struct RunStop: Sendable, Equatable {
        public let runID: String
        public let isUnresponsive: Bool
    }

    public enum FollowUpMode: String, Sendable {
        case steer, followup, collect
    }

    public var runStop: RunStop?
    public var providerWait: ThreadProviderWait?
    /// Nil when the card names none or names one this app does not know.
    public var followUpMode: FollowUpMode?
    /// Whether the running turn takes a message now. Nil without a turn, and from an older host, which then decides itself.
    public var canPromoteToSteer: Bool?
    public var goal: ThreadProviderGoalSnapshot?
    /// The run Persistence mode paused and can still continue.
    public var persistencePausedRunID: String?
    /// The provider runs this subagent by itself, so it takes no messages (RN isProviderNativeSubagentThread).
    public var isProviderSubagent = false

    public init() {}

    public init(card: [String: Any]) {
        // A thread that stopped writing keeps none of its live state (RN `threadProjection.ts`, `fenced`).
        let isFenced = card["fenced"] is [String: Any]
        if !isFenced, let stop = card["runStop"] as? [String: Any], let runID = Self.text(stop["runId"]) {
            runStop = RunStop(runID: runID, isUnresponsive: Self.text(stop["unresponsiveAt"]) != nil)
        }
        if !isFenced { providerWait = (card["providerWait"] as? [String: Any]).flatMap(ThreadProviderWait.init(wire:)) }
        followUpMode = Self.text(card["followUpMode"]).flatMap(FollowUpMode.init(rawValue:))
        canPromoteToSteer = card["canPromoteToSteer"] as? Bool
        goal = (card["goal"] as? [String: Any]).flatMap(Self.goal(wire:))
        persistencePausedRunID = Self.text(card["persistencePausedRunId"])
        let relationship = Self.text((card["parent"] as? [String: Any])?["relationship"]) ?? Self.text(card["kind"])
        isProviderSubagent = Self.text(card["creationSource"]) == "provider" && relationship == "subagent"
    }

    static func goal(wire: [String: Any]) -> ThreadProviderGoalSnapshot? {
        guard let status = text(wire["status"]) else { return nil }
        let number = LiveGoatCoreClientProjections.uint64Value
        return ThreadProviderGoalSnapshot(
            objective: (wire["objective"] as? String) ?? "", status: status,
            tokensUsed: number(wire["tokensUsed"]), tokenBudget: number(wire["tokenBudget"]),
            timeUsedSeconds: number(wire["timeUsedSeconds"]), checks: number(wire["checks"]), lastCheck: wire["lastCheck"] as? String
        )
    }

    static func text(_ value: Any?) -> String? {
        guard let trimmed = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
        return trimmed
    }
}

/// The active run's wait on its model (`ProviderWait`, card.rs).
public struct ThreadProviderWait: Sendable, Equatable {
    public enum State: String, Sendable {
        case retrying, silent, exhausted
    }

    public let state: State
    public let runID: String
    public let failureClass: String?
    public let failureMessage: String?
    public let attempt: Int?
    public let maxAttempts: Int?
    public let since: Date?
    public let nextRetryAt: Date?
    public let givesUpAt: Date?

    init?(wire: [String: Any]) {
        let text = ThreadTurnControlState.text
        guard let state = text(wire["state"]).flatMap(State.init(rawValue:)), let runID = text(wire["runId"]) else { return nil }
        func date(_ key: String) -> Date? { LiveGoatCoreClientProjections.parseSingleDate(wire, keys: [key]) }
        let failure = wire["failure"] as? [String: Any], retry = wire["retry"] as? [String: Any]
        self.state = state
        self.runID = runID
        failureClass = text(failure?["class"])
        failureMessage = text(failure?["message"])
        attempt = (retry?["attempt"] as? NSNumber)?.intValue
        maxAttempts = (retry?["maxAttempts"] as? NSNumber)?.intValue
        since = date("since")
        nextRetryAt = date("nextRetryAt")
        givesUpAt = date("givesUpAt")
    }
}
