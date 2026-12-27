import Foundation

/// What every window of the app shows. The computers and the reconnect logic know one app, so they get the windows joined:
/// the app is on screen while any window is.
final class ScenePresenceRegistry: @unchecked Sendable {
    static let shared = ScenePresenceRegistry()

    private let lock = NSLock()
    /// The window that changed last comes last.
    private var scenes: [(id: UUID, shows: ResolvedOnScreenPresence)] = []

    func report(_ shows: ResolvedOnScreenPresence, from id: UUID) -> ResolvedOnScreenPresence {
        lock.withLock {
            if let index = scenes.firstIndex(where: { $0.id == id }) {
                guard scenes[index].shows != shows else { return Self.joined(scenes.map(\.shows)) }
                scenes.remove(at: index)
            }
            scenes.append((id, shows))
            return Self.joined(scenes.map(\.shows))
        }
    }

    /// Nil when the window never reported.
    func remove(_ id: UUID) -> ResolvedOnScreenPresence? {
        lock.withLock {
            guard let index = scenes.firstIndex(where: { $0.id == id }) else { return nil }
            scenes.remove(at: index)
            return Self.joined(scenes.map(\.shows))
        }
    }

    /// The window in front gives the tab and the bot. Threads count from every focused window, and from the visible ones when
    /// none is focused, as for a single window.
    static func joined(_ scenes: [ResolvedOnScreenPresence]) -> ResolvedOnScreenPresence {
        guard scenes.count != 1 else { return scenes[0] }
        let visible = scenes.filter(\.presence.visible), focused = visible.filter(\.presence.focused)
        let counted = focused.isEmpty ? visible : focused
        guard let front = counted.last ?? scenes.last else {
            return ResolvedOnScreenPresence(
                presence: ClientPresenceState(focused: false, visible: false), foregroundSnapshot: ForegroundPresenceSnapshot()
            )
        }
        var seen = Set<String>()
        let threads = counted.reversed().flatMap(\.presence.activeThreadIDs).filter { seen.insert($0).inserted }
        return ResolvedOnScreenPresence(
            presence: ClientPresenceState(
                focused: !focused.isEmpty, visible: !visible.isEmpty, mode: front.presence.mode, activeThreadIDs: threads,
                selectedInboxRequestID: front.presence.selectedInboxRequestID,
                voiceActive: scenes.contains(where: \.presence.voiceActive), bannersDeliverable: front.presence.bannersDeliverable
            ),
            foregroundSnapshot: ForegroundPresenceSnapshot(
                isAppActive: !focused.isEmpty, isVisible: !visible.isEmpty, mode: front.foregroundSnapshot.mode, activeThreadIDs: threads,
                activeBotID: front.foregroundSnapshot.activeBotID, activeEnvironmentID: front.foregroundSnapshot.activeEnvironmentID
            )
        )
    }
}

/// One window's part of the app's presence. It ends with the window.
final class ScenePresence: Sendable {
    private let id = UUID()
    private let client: any GoatCoreClientProtocol
    private let registry: ScenePresenceRegistry
    private let store: ForegroundPresenceStore

    init(client: any GoatCoreClientProtocol, registry: ScenePresenceRegistry = .shared, store: ForegroundPresenceStore = .shared) {
        self.client = client
        self.registry = registry
        self.store = store
    }

    deinit {
        if let rest = registry.remove(id) { publish(rest) }
    }

    func report(_ shows: ResolvedOnScreenPresence) {
        publish(registry.report(shows, from: id))
    }

    private func publish(_ joined: ResolvedOnScreenPresence) {
        store.update(joined.foregroundSnapshot)
        (client as? any LivePresenceAndPushClient)?.updateClientPresence(joined.presence)
    }
}
