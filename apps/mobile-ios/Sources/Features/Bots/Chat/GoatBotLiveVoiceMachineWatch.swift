import Foundation

/// Ends a voice call once its computer is removed from this phone. A call outlives the screen that started it, so this
/// lives as long as the app, from the first bot screen on. A computer that is only offline stays paired and keeps its call.
@MainActor
final class GoatBotLiveVoiceMachineWatch {
    static let shared = GoatBotLiveVoiceMachineWatch(store: .shared)

    private let store: ThreadLiveVoiceSessionStore
    private var paired: Set<String> = []
    private var readPaired: (@MainActor () -> Set<String>?)?
    private var observers: Observers?

    private final class Observers: @unchecked Sendable {
        private let tokens: [any NSObjectProtocol]
        init(_ tokens: [any NSObjectProtocol]) { self.tokens = tokens }
        deinit { tokens.forEach(NotificationCenter.default.removeObserver) }
    }

    init(store: ThreadLiveVoiceSessionStore) { self.store = store }

    /// Reads the computers paired in `client` now and after each change.
    func follow(client: any GoatCoreClientProtocol) {
        follow(paired: {
            guard let live = unwrapReadySyncLiveBotClient(client) else { return nil }
            return live.lock.withLock { Set(live.pairedMachines.keys) }
        })
    }

    func follow(paired read: @escaping @MainActor () -> Set<String>?) {
        readPaired = read
        check()
        guard observers == nil else { return }
        // Removing a computer reports its terminals first; the workspace follows once a screen loads it.
        observers = Observers([Notification.Name.goatLiveWorkspaceDidChange, .goatLiveTerminalsDidChange].map { name in
            NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { [weak self] _ in
                Task { @MainActor in self?.check() }
            }
        })
    }

    func check() {
        guard let now = readPaired?(), now != paired else { return }
        // Only a computer seen here before was removed. A list that has not loaded yet names none.
        let removed = paired.subtracting(now)
        paired = now
        guard let machineID = store.machineID, removed.contains(machineID) else { return }
        Task {
            guard store.machineID == machineID, !paired.contains(machineID) else { return }
            await store.endAndDismiss(reason: "machine_removed")
        }
    }
}
