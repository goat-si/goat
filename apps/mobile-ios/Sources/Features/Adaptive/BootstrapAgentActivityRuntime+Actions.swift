import Foundation

/// Taps on the Live Activity. The system runs them in this app, which it starts in the background when needed.
extension BootstrapAgentActivityRuntime {
    /// Connecting, asking the computer again and sending all have to fit in here.
    static let actionTimeLimit: Duration = .seconds(20)

    /// Each request and each run takes one tap. The card is drawn again afterwards, without the buttons of this one.
    func perform(_ action: LiveActivityAction, timeLimit: Duration = actionTimeLimit) async {
        guard actionLedger.claim(action.key) else { return }
        if let service = await actionServiceProvider() {
            await withTaskGroup(of: Void.self) { group in
                group.addTask {
                    do {
                        try await service.performLiveActivityAction(action) { try Task.checkCancellation() }
                    } catch {
                        GoatCoreLog.info("Live Activity action not confirmed: \(type(of: error))")
                    }
                }
                group.addTask { try? await Task.sleep(for: timeLimit) }
                await group.next()
                group.cancelAll()
            }
        }
        await redrawCard()
    }

    /// Draws the card from what the client knows now, without the wait that bundles ordinary progress.
    @MainActor
    func redrawCard() async {
        if let snapshot = try? await clientProvider()?.loadWorkspaceSnapshot() { await publish(snapshot: snapshot) }
        await handleSceneDidEnterBackgroundAsync()
    }

    /// The buttons of a card that is drawn now.
    @MainActor
    func cardContext() async -> LiveActivityCardContext {
        let service = await actionServiceProvider(), ledger = actionLedger
        return LiveActivityCardContext(
            showsRequestText: showsRequestTextProvider(),
            runID: { service?.liveActivityRunID(environmentID: $0, threadID: $1) },
            hidesRequests: { service?.hidesInboxRequests(environmentID: $0) ?? true },
            isTaken: { ledger.has($0) }
        )
    }
}

/// Where the intents of the Live Activity (Extensions/LiveActivityIntents) reach the running app.
public final class LiveActivityActionCenter: @unchecked Sendable {
    public static let shared = LiveActivityActionCenter()
    private let lock = NSLock()
    private var handler: (@Sendable (LiveActivityAction) async -> Void)?

    public func install(_ handler: @escaping @Sendable (LiveActivityAction) async -> Void) { lock.withLock { self.handler = handler } }

    public func perform(_ action: LiveActivityAction) async { await lock.withLock { handler }?(action) }
}

#if canImport(SwiftUI)
extension LiveActivityActionCenter {
    /// The same order as an answer from a notification: wait for the move of old data, act, then let go of the files that the
    /// system does not allow a sleeping app to hold.
    func install(bootstrap: GoatAppBootstrap) {
        install { [weak bootstrap] action in
            guard let bootstrap, await bootstrap.awaitCutoverMigration(waitForUnlock: false).allowsClientStartup else { return }
            await SettingsPreferences.app.waitUntilHydrated()
            await bootstrap.agentActivityRuntime.perform(action)
            #if canImport(UIKit)
            await BackgroundAppRefreshCoordinator.quiesceBackgroundSQLiteIfNeeded(bootstrap: bootstrap)
            #endif
        }
    }
}
#endif
