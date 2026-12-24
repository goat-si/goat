import Foundation

/// Usage tabs. React Native `usageTabs.ts:1-37`.
public enum UsageTab: String, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case fleet
    case limits
    case usage

    public var id: String { rawValue }

    /// `usageTabs.ts:4-10`.
    public var label: String {
        switch self {
        case .fleet: return GoatL10n.sourceText("Fleet")
        case .limits: return GoatL10n.sourceText("Remaining")
        case .usage: return GoatL10n.sourceText("Tokens & cost")
        }
    }
}

public struct UsageTabOption: Sendable, Equatable, Identifiable {
    public var value: UsageTab
    public var label: String
    public var id: String { value.rawValue }

    public init(value: UsageTab, label: String) {
        self.value = value
        self.label = label
    }
}

/// `usageTabs.ts:13-19`.
public struct FleetTabEnvironment: Sendable, Equatable {
    public var enabled: Bool
    public var connected: Bool
    public var hubEnabled: Bool

    public init(enabled: Bool, connected: Bool, hubEnabled: Bool = false) {
        self.enabled = enabled
        self.connected = connected
        self.hubEnabled = hubEnabled
    }
}

/// `usageTabs.ts:26-33`. Fleet shows once this phone reaches more than one server, or a connected hub.
public func showsFleetTab(_ environments: some Sequence<FleetTabEnvironment>) -> Bool {
    var reached = 0
    for environment in environments {
        if environment.connected && environment.hubEnabled {
            return true
        }
        if environment.enabled || environment.connected {
            reached += 1
        }
    }
    return reached > 1
}

/// `usageTabs.ts:35-37`.
public func usageTabOptions(fleetVisible: Bool) -> [UsageTabOption] {
    let pair = [
        UsageTabOption(value: .limits, label: UsageTab.limits.label),
        UsageTabOption(value: .usage, label: UsageTab.usage.label),
    ]
    guard fleetVisible else { return pair }
    return [UsageTabOption(value: .fleet, label: UsageTab.fleet.label)] + pair
}

/// `usageTabs.ts:43-56`. The person's pick wins, then the link, then Fleet when it shows.
public func resolveUsageTab(choice: UsageTab?, param: String?, fleetVisible: Bool) -> UsageTab {
    let linked: UsageTab? = {
        switch param {
        case "usage": return .usage
        case "limits": return .limits
        case "fleet": return .fleet
        default: return nil
        }
    }()
    let wanted = choice ?? linked
    switch wanted {
    case .usage, .limits:
        return wanted ?? .limits
    case .fleet:
        return fleetVisible ? .fleet : .limits
    case nil:
        return fleetVisible ? .fleet : .limits
    }
}
