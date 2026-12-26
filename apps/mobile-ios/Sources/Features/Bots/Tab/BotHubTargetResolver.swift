import Foundation

/// Pool ownership reading for a paired environment (RN `mobilePoolOwner.ts` + #6860 / #6827).
public enum BotPoolReading: Sendable, Equatable, Hashable {
    /// Explicitly known to be a standalone host (not pooled).
    case standalone
    /// Host is pooled, waiting for a ready Pool owner election/heartbeat.
    case waiting
    /// Host reported a ready Pool owner (`host_status.poolOwner.nodeId`).
    case ready(ownerNodeID: String)
}

/// Candidate machine evaluated for Fleet Hub bot creation targeting.
public struct BotHubTargetCandidate: Sendable, Equatable, Hashable {
    public let environmentID: String
    public let nodeID: String
    public let name: String
    public let available: Bool
    /// True when this candidate is a remote fleet relay (not directly paired over Pen).
    public let isRemoteRelay: Bool

    public init(
        environmentID: String,
        nodeID: String,
        name: String,
        available: Bool,
        isRemoteRelay: Bool = false
    ) {
        self.environmentID = environmentID
        self.nodeID = nodeID
        self.name = name
        self.available = available
        self.isRemoteRelay = isRemoteRelay
    }
}

/// Result of resolving the target machine for creating a new bot in an Auto-Hub fleet (#6860 / #6827).
public enum BotHubCreationTarget: Sendable, Equatable, Hashable {
    /// No Auto-Hub pool applies; use normal standalone machine selection.
    case standalone
    /// Pool ownership is still settling (`"Finding your default machine…"`).
    case waiting
    /// Directly paired, online Hub (or standalone) target.
    case direct(environmentID: String, name: String, isHub: Bool)
    /// Directly paired Hub is currently offline (`"{name} is offline."`).
    case offline(name: String)
    /// Fleet Hub is not directly paired to this phone (`"Bots on {name} are created from a computer, or pair this phone with it."`).
    case unpaired(name: String)

    public var directEnvironmentID: String? {
        if case .direct(let envID, _, _) = self { return envID }
        return nil
    }

    public var isHubTarget: Bool {
        if case .direct(_, _, let isHub) = self { return isHub }
        return false
    }

    public func blockNotice(locale: Locale = GoatL10n.activeLocale) -> String? {
        switch self {
        case .standalone, .direct:
            return nil
        case .waiting:
            return GoatL10n.sourceText("Finding your default machine…", locale: locale)
        case .offline(let name):
            let host = name.trimmingCharacters(in: .whitespacesAndNewlines)
            let label = host.isEmpty ? GoatL10n.sourceText("Hub computer", locale: locale) : host
            return GoatL10n.sourceText("\(label) is offline.", locale: locale)
        case .unpaired(let name):
            let host = name.trimmingCharacters(in: .whitespacesAndNewlines)
            if host.isEmpty {
                return GoatL10n.sourceText("Bots on this computer are created from a computer, or pair this phone with it.", locale: locale)
            }
            return GoatL10n.sourceText("Bots on \(host) are created from a computer, or pair this phone with it.", locale: locale)
        }
    }
}

/// Resolved snapshot handed to `BotsTabView` / `NewBotSheetModel` when opening New Bot.
public struct BotHubTargetSnapshot: Sendable, Equatable {
    public let target: BotHubCreationTarget
    /// Online, directly paired machines where local bot commands are allowed (never non-Hub secondaries).
    public let allowedMachines: [NewBotSheetModel.MachineChoice]
    /// Environment ID of the active Fleet Hub if directly paired and known.
    public let hubEnvironmentID: String?
    /// Display name of the active Fleet Hub if known.
    public let hubName: String?

    public init(
        target: BotHubCreationTarget,
        allowedMachines: [NewBotSheetModel.MachineChoice],
        hubEnvironmentID: String? = nil,
        hubName: String? = nil
    ) {
        self.target = target
        self.allowedMachines = allowedMachines
        self.hubEnvironmentID = hubEnvironmentID
        self.hubName = hubName
    }
}

/// Pure #6860 / #6827 Auto-Hub bot creation & local-command gating rules matching RN
/// `apps/mobile/src/state/execution-machine/mobileExecutionMachine.ts` (`resolvePoolBotCreationTarget`)
/// and `apps/mobile/src/features/goat-bot/mobilePoolOwner.ts` (`localBotCommandsAllowed`).
public enum BotHubTargetResolver {
    /// Returns true if local bot commands (`create_bot`, etc.) may target `environmentID`.
    /// A pooled secondary whose ready Pool owner is another node rejects local bot writes.
    public static func localBotCommandsAllowed(
        environmentID: String,
        candidates: [BotHubTargetCandidate],
        poolReadings: [String: BotPoolReading]
    ) -> Bool {
        guard let candidate = candidates.first(where: { $0.environmentID == environmentID }),
              !candidate.isRemoteRelay else {
            return false
        }
        guard let reading = poolReadings[environmentID] else {
            return true
        }
        switch reading {
        case .standalone:
            return true
        case .waiting:
            return false
        case .ready(let ownerNodeID):
            return ownerNodeID == candidate.environmentID || ownerNodeID == candidate.nodeID
        }
    }

    /// Resolves the Fleet Hub target for Auto-Hub bot creation, matching RN `resolvePoolBotCreationTarget`:
    /// - Consults `primaryEnvironmentID`'s pool reading first so an explicit standalone primary is NEVER
    ///   hijacked by an unrelated pooled environment.
    /// - Never falls back to a non-Hub secondary.
    public static func resolve(
        primaryEnvironmentID: String?,
        candidates: [BotHubTargetCandidate],
        poolReadings: [String: BotPoolReading]
    ) -> BotHubCreationTarget {
        let primaryReading: BotPoolReading? = primaryEnvironmentID.flatMap { poolReadings[$0] }
        let effectiveReading: BotPoolReading?
        if let primaryReading {
            effectiveReading = primaryReading
        } else {
            effectiveReading = poolReadings.values.first(where: { reading in
                if case .standalone = reading { return false }
                return true
            })
        }

        guard let effectiveReading else { return .standalone }
        switch effectiveReading {
        case .standalone:
            return .standalone
        case .waiting:
            return .waiting
        case .ready(let hubNodeID):
            if let directHub = candidates.first(where: {
                !$0.isRemoteRelay && ($0.nodeID == hubNodeID || $0.environmentID == hubNodeID)
            }) {
                guard directHub.available else {
                    return .offline(name: directHub.name)
                }
                if let hubReading = poolReadings[directHub.environmentID] {
                    switch hubReading {
                    case .waiting:
                        return .waiting
                    case .ready(let hubOwnOwner) where hubOwnOwner != hubNodeID && hubOwnOwner != directHub.environmentID && hubOwnOwner != directHub.nodeID:
                        return .waiting
                    case .standalone, .ready:
                        break
                    }
                }
                return .direct(environmentID: directHub.environmentID, name: directHub.name, isHub: true)
            }
            let listedHub = candidates.first(where: { $0.nodeID == hubNodeID || $0.environmentID == hubNodeID })
            return .unpaired(name: listedHub?.name ?? hubNodeID)
        }
    }
}
