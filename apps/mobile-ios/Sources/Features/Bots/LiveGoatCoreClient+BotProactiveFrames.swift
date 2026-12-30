import Foundation

/// The newest briefing each computer pushed with `proactive_changed`.
final class LiveProactiveFrameStore: @unchecked Sendable {
    private let lock = NSLock()
    private var latestByEnvironment: [String: [String: Any]] = [:]

    func update(environmentID: String, status: [String: Any]) {
        guard let briefing = status["latestBriefing"] as? [String: Any] else { return }
        lock.withLock { latestByEnvironment[environmentID] = briefing }
    }

    func latest(environmentID: String) -> [String: Any]? { lock.withLock { latestByEnvironment[environmentID] } }

    /// The host took this phone's answer. Its push can arrive after the next read of the chat.
    func settle(environmentID: String, briefingID: String) {
        lock.withLock {
            guard latestByEnvironment[environmentID]?["id"] as? String == briefingID else { return }
            latestByEnvironment[environmentID]?["status"] = "read"
        }
    }

    func clearEnvironment(_ environmentID: String) { lock.withLock { latestByEnvironment[environmentID] = nil } }
}

/// What the last push says about the main bot's briefing.
enum GoatBotBriefingPush: Sendable, Equatable {
    case unread(GoatBotBriefing)
    /// Read or dismissed, here or on another device.
    case settled(id: String)
}

extension LiveGoatCoreClientBotSettingsStore {
    func handleProactiveChangedFrame(_ root: [String: Any], environmentID: String) -> Bool {
        let status = root["status"] as? [String: Any] ?? [:]
        if let discordConfigured = status["discordTokenConfigured"] as? Bool {
            updateLocalProactiveDiscordToken(environmentID: environmentID, configured: discordConfigured)
        }
        proactive.update(environmentID: environmentID, status: status)
        return true
    }
}

extension LiveGoatCoreClient {
    func pushedBriefing(environmentID: String, rawBotID: String) -> GoatBotBriefingPush? {
        guard let pushed = frames.botSettings.proactive.latest(environmentID: environmentID) else { return nil }
        if let briefing = projectBriefing(pushed, environmentID: environmentID, rawBotID: rawBotID) { return .unread(briefing) }
        return Self.isUnreadProactiveBriefing(pushed)
            ? nil : LiveGoatCoreClientBotSettingsStore.nonEmpty(pushed["id"]).map(GoatBotBriefingPush.settled)
    }

    /// A live bot ID must name its host. Never resolve an unscoped ID to the active machine.
    func liveBotEnvironmentID(botID: String) throws -> String {
        guard let scoped = HostScopedThreadID.parse(botID) else {
            throw GoatCoreError.rpcFailure(message: "GOAT Bot has no computer identity")
        }
        return scoped.environmentID
    }
}
