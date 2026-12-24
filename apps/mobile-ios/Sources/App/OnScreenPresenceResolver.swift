import Foundation

/// Resolved on-screen presence bundle emitted to both `SetClientPresence` RPCs (`S1-01`)
/// and local `ForegroundPresenceStore` (`S5-02` foreground push suppression).
public struct ResolvedOnScreenPresence: Sendable, Equatable {
    public let presence: ClientPresenceState
    public let foregroundSnapshot: ForegroundPresenceSnapshot

    public init(presence: ClientPresenceState, foregroundSnapshot: ForegroundPresenceSnapshot) {
        self.presence = presence
        self.foregroundSnapshot = foregroundSnapshot
    }
}

/// Pure resolver computing which thread or GOAT Bot session is actively visible on screen (`S1-01`)
/// from scene phase, tab/settings state, navigation stack/modals, and hydrated bot roster items.
public enum OnScreenPresenceResolver {
    public static func resolve(
        scenePhase: AppSceneLifecyclePhase,
        selectedTab: WorkspaceTab,
        isSettingsOpen: Bool,
        path: [GoatRoute],
        presentations: [GoatPresentedLayer],
        bots: [BotRosterItem]
    ) -> ResolvedOnScreenPresence {
        let isActive = (scenePhase == .active)
        let isVisible = (scenePhase != .background)
        let mode = isSettingsOpen ? "settings" : selectedTab.rawValue

        guard isVisible, !isSettingsOpen else {
            let presence = ClientPresenceState(
                focused: isActive,
                visible: isVisible,
                mode: mode,
                activeThreadIDs: []
            )
            let snapshot = ForegroundPresenceSnapshot(
                isAppActive: isActive,
                isVisible: isVisible,
                mode: mode,
                activeThreadIDs: [],
                activeBotID: nil,
                activeEnvironmentID: nil
            )
            return ResolvedOnScreenPresence(presence: presence, foregroundSnapshot: snapshot)
        }

        let topRoute: GoatRoute? = {
            if let topLayer = presentations.last {
                return topLayer.path.last ?? topLayer.root
            }
            return path.last
        }()

        var activeThreads: [String] = []
        var activeBotID: String?
        var activeEnvironmentID: String?

        switch topRoute {
        case .thread(.existing(let ref)):
            let scoped = hostScopedThreadID(threadID: ref.threadId, environmentID: ref.environmentId)
            if !scoped.isEmpty {
                activeThreads = [scoped]
            }
            activeEnvironmentID = ref.environmentId.isEmpty
                ? HostScopedThreadID.environmentID(from: scoped)
                : ref.environmentId

        case .goatBot(let requestedBotID, let rosterEnvironmentID):
            let matchedBot = resolveVisibleBot(
                requestedBotID: requestedBotID,
                rosterEnvironmentID: rosterEnvironmentID,
                bots: bots
            )
            let resolvedBotID = matchedBot?.id ?? requestedBotID?.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedEnvID = matchedBot?.machineID ?? rosterEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
            activeBotID = (resolvedBotID?.isEmpty == false) ? resolvedBotID : nil
            activeEnvironmentID = (resolvedEnvID?.isEmpty == false) ? resolvedEnvID : nil
            if let sessionThread = matchedBot?.activeThreadID?.trimmingCharacters(in: .whitespacesAndNewlines),
               !sessionThread.isEmpty {
                let scoped = hostScopedThreadID(threadID: sessionThread, environmentID: activeEnvironmentID ?? "")
                if !scoped.isEmpty {
                    activeThreads = [scoped]
                }
            }

        default:
            break
        }

        let presence = ClientPresenceState(
            focused: isActive,
            visible: isVisible,
            mode: mode,
            activeThreadIDs: activeThreads
        )
        let snapshot = ForegroundPresenceSnapshot(
            isAppActive: isActive,
            isVisible: isVisible,
            mode: mode,
            activeThreadIDs: activeThreads,
            activeBotID: activeBotID,
            activeEnvironmentID: activeEnvironmentID
        )
        return ResolvedOnScreenPresence(presence: presence, foregroundSnapshot: snapshot)
    }

    private static func resolveVisibleBot(
        requestedBotID: String?,
        rosterEnvironmentID: String?,
        bots: [BotRosterItem]
    ) -> BotRosterItem? {
        let trimmedBot = requestedBotID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedEnv = rosterEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let hasEnv = (trimmedEnv?.isEmpty == false)
        if let trimmedBot, !trimmedBot.isEmpty {
            if let trimmedEnv, hasEnv {
                // Strictly require both botId and environmentId match to prevent cross-host collision.
                return bots.first(where: { $0.id == trimmedBot && $0.machineID == trimmedEnv })
            }
            return bots.first(where: { $0.id == trimmedBot })
        }
        let pool: [BotRosterItem] = if let trimmedEnv, hasEnv {
            bots.filter { $0.machineID == trimmedEnv }
        } else {
            bots
        }
        return pool.first(where: { Self.isMainBotID($0.id) }) ?? pool.first
    }

    private static func isMainBotID(_ id: String) -> Bool {
        let lower = id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return lower == "goat" || lower == "bot-main" || lower == "main"
    }

    private static func hostScopedThreadID(threadID: String, environmentID: String) -> String {
        let trimmedThread = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedThread.isEmpty else { return "" }
        if HostScopedThreadID.environmentID(from: trimmedThread) != nil {
            return trimmedThread
        }
        let trimmedEnv = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedEnv.isEmpty else { return trimmedThread }
        return HostScopedThreadID.format(environmentID: trimmedEnv, threadID: trimmedThread)
    }
}
