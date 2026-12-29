import Foundation

/// Taps on the Live Activity. The system runs them in this app, which it starts in the background when needed.
extension BootstrapAgentActivityRuntime {
    /// Connecting, asking the computer again and sending all have to fit in here.
    static let actionTimeLimit: Duration = .seconds(20)

    /// Each request and each run takes one tap. The card is drawn again afterwards, without the buttons of this one.
    func perform(_ action: LiveActivityAction, timeLimit: Duration = actionTimeLimit) async {
        guard actionLedger.claim(action.key) else { return }
        await MainActor.run { mainActorState.lastAction = action }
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
        await redrawCard(after: action)
    }

    /// Draws the card from what the client knows now, without the wait that bundles ordinary progress. When the computer cannot
    /// be reached, the card stays, says that it is out of date, and has no buttons.
    @MainActor
    private func redrawCard(after action: LiveActivityAction) async {
        if let snapshot = try? await clientProvider()?.loadWorkspaceSnapshot(), await knows(action, snapshot) {
            mainActorState.lastAction = nil
            await publish(snapshot: snapshot)
            await handleSceneDidEnterBackgroundAsync()
        } else {
            startOnMainActorIfNeeded()
            await mainActorState.liveActivityBridge?.markOutOfDate()
        }
    }

    /// The snapshot is about the computer as it is now. A computer that is still being dialled is listed too.
    @MainActor
    private func knows(_ action: LiveActivityAction, _ snapshot: WorkspaceSnapshot) async -> Bool {
        guard snapshot.threads.contains(where: {
            $0.machineID == action.environmentID && HostScopedThreadID.rawThreadID(from: $0.id) == action.threadID
        }) else { return false }
        return await actionServiceProvider()?.isAttached(environmentID: action.environmentID) ?? false
    }

    @MainActor
    public func publish(snapshot: WorkspaceSnapshot) async {
        startOnMainActorIfNeeded()
        guard let coordinator = mainActorState.coordinator else { return }
        mainActorState.lastSnapshot = snapshot
        // Threads of a computer that is away are not on the card. That must not end a card that someone just tapped: it would
        // look as if the tap had worked.
        mainActorState.publishCount += 1
        let turn = mainActorState.publishCount
        var isAway = false
        if let action = mainActorState.lastAction { isAway = !(await knows(action, snapshot)) }
        let card = await cardContext()
        // A newer snapshot came in the meantime.
        guard turn == mainActorState.publishCount else { return }
        let enabled = liveActivitiesEnabledProvider(), now = nowProvider()
        let input = WorkspaceAgentActivityProjector.makeInput(from: snapshot, liveActivitiesEnabled: enabled, now: now, card: card)
        if isAway, enabled != false, LocalAgentActivity.build(threads: input.threads, now: now) == nil { return }
        await coordinator.publish(input)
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
    /// The same order as an answer from a notification: wait for the move of old data, initialize the live
    /// client if cold-launched in the background, act, then let go of the files that the system does not
    /// allow a sleeping app to hold.
    func install(bootstrap: GoatAppBootstrap) {
        install { [weak bootstrap] action in
            guard let bootstrap, await bootstrap.awaitCutoverMigration(waitForUnlock: false).allowsClientStartup else { return }
            await Task.detached(priority: .userInitiated) {
                _ = bootstrap.resolveLiveClientPostCutover()
            }.value
            await SettingsPreferences.app.waitUntilHydrated()
            await bootstrap.agentActivityRuntime.perform(action)
            #if canImport(UIKit)
            await BackgroundAppRefreshCoordinator.quiesceBackgroundSQLiteIfNeeded(bootstrap: bootstrap)
            #endif
        }
    }
}
#endif
