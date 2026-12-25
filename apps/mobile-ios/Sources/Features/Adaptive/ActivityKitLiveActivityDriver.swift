// ActivityKit Live Activity driver.
// Port of origin/goat2:apps/mobile/src/features/agent-awareness/agentLiveActivity.ios.ts.

#if canImport(ActivityKit) && os(iOS)
import Foundation
import ActivityKit
#endif

// MARK: - Platform drivers

#if canImport(ActivityKit) && os(iOS)
public struct GoatAgentActivityAttributes: ActivityAttributes, Sendable {
    public typealias ContentState = AgentActivityContent

    public init() {}
}

@MainActor
public final class ActivityKitLiveActivityDriver: LiveActivityDriving {
    private let allowSimulator: Bool
    private let bundle: Bundle
    private let environment: [String: String]

    public init(
        allowSimulator: Bool = false,
        bundle: Bundle = .main,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) {
        self.allowSimulator = allowSimulator
        self.bundle = bundle
        self.environment = environment
    }

    public var isSupported: Bool {
        if NSClassFromString("XCTestCase") != nil
            || environment["XCTestConfigurationFilePath"] != nil
            || environment["XCTestBundlePath"] != nil {
            return false
        }
        #if targetEnvironment(simulator)
        if !allowSimulator { return false }
        #endif
        guard bundle.object(forInfoDictionaryKey: "NSSupportsLiveActivities") as? Bool == true else {
            return false
        }
        return ActivityAuthorizationInfo().areActivitiesEnabled
    }

    public func currentActivityIDs() -> [String] {
        Activity<GoatAgentActivityAttributes>.activities.compactMap { activity in
            switch activity.activityState {
            case .active, .stale:
                return activity.id
            default:
                return nil
            }
        }
    }

    public func currentContent(_ id: String) -> AgentActivityContent? {
        Activity<GoatAgentActivityAttributes>.activities.first { $0.id == id }?.content.state
    }

    public func dismissEnded() async {
        let finished = Activity<GoatAgentActivityAttributes>.activities.filter {
            $0.activityState == .ended || $0.activityState == .dismissed
        }
        for activity in finished {
            // Activity is not Sendable and end(_:) suspends. Safe: this method awaits each
            // end itself, and GoatLiveActivityBridge runs one driver call at a time.
            nonisolated(unsafe) let ending = activity
            await ending.end(nil, dismissalPolicy: .immediate)
        }
    }

    public func start(_ content: AgentActivityContent, staleDate: Date) -> String? {
        do {
            let activity = try Activity.request(
                attributes: GoatAgentActivityAttributes(),
                content: ActivityContent(state: content, staleDate: staleDate),
                pushType: nil
            )
            return activity.id
        } catch {
            return nil
        }
    }

    public func update(_ id: String, content: AgentActivityContent, staleDate: Date) async {
        guard let activity = Activity<GoatAgentActivityAttributes>.activities.first(where: { $0.id == id }) else {
            return
        }
        // Activity is not Sendable and update(_:) suspends. Safe: one in-flight driver call on the main actor.
        nonisolated(unsafe) let updating = activity
        await updating.update(ActivityContent(state: content, staleDate: staleDate))
    }

    public func end(_ id: String, policy: LiveActivityDismissalPolicy) async {
        guard let activity = Activity<GoatAgentActivityAttributes>.activities.first(where: { $0.id == id }) else {
            return
        }
        let dismissal: ActivityUIDismissalPolicy = policy == .immediate ? .immediate : .default
        // Activity is not Sendable and end(_:) suspends. Safe: one in-flight driver call on the main actor.
        nonisolated(unsafe) let ending = activity
        await ending.end(nil, dismissalPolicy: dismissal)
    }
}
#endif
