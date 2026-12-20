import Foundation
#if canImport(UserNotifications)
import UserNotifications
#endif

extension LiveGoatCoreClient {
    func handlePhoneAlertFrame(environmentID: String, socketID: String, event: HostPhoneAlertEvent) {
        _ = socketID
        guard phoneAlertCoordinator.claimAlertEvent(event.eventID) else { return }
        let (privacy, appActiveOverride, testDeliver) = lock.withLock {
            (notificationPrivacy, phoneAlertAppActiveOverrideForTesting, onPhoneAlertDeliveredForTesting)
        }
        let presence = presenceAndPush.currentPresence()
        let appActive = appActiveOverride ?? (presence.focused && presence.visible)
        let pushRegistered = presenceAndPush.pushTarget(for: environmentID) != nil
        guard PhoneAlertCoordinator.shouldShowAlert(event, appActive: appActive, pushRegistered: pushRegistered) else {
            return
        }
        let scopedID = HostScopedThreadID.format(environmentID: environmentID, threadID: event.threadID)
        let threadTitle = frames.liveThreads().first(where: { $0.id == scopedID })?.title
        let payload = PhoneAlertCoordinator.buildPayload(
            alert: event,
            privacy: privacy,
            threadTitle: threadTitle
        )
        NotificationCenter.default.post(
            name: .goatLivePhoneAlertDidReceive,
            object: payload
        )
        if let testDeliver {
            testDeliver(payload)
            return
        }
        #if canImport(UserNotifications)
        if Bundle.main.bundleURL.pathExtension == "app" {
            let content = UNMutableNotificationContent()
            content.title = payload.title
            content.body = payload.body
            content.sound = .default
            content.threadIdentifier = payload.collapseID
            content.userInfo = payload.userInfo
            let request = UNNotificationRequest(identifier: payload.identifier, content: content, trigger: nil)
            UNUserNotificationCenter.current().add(request, withCompletionHandler: nil)
        }
        #endif
    }

    final class SingleShotSignal: @unchecked Sendable {
        private let lock = NSLock()
        private var signaled = false
        private var continuation: CheckedContinuation<Void, Never>?

        func signal() {
            let cont: CheckedContinuation<Void, Never>? = lock.withLock {
                guard !signaled else { return nil }
                signaled = true
                let pending = continuation
                continuation = nil
                return pending
            }
            cont?.resume()
        }

        func wait() async {
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                let shouldResumeNow = lock.withLock { () -> Bool in
                    if signaled { return true }
                    continuation = cont
                    return false
                }
                if shouldResumeNow {
                    cont.resume()
                }
            }
        }
    }

    /// Pen-safe bot hydration entrypoint.
    ///
    /// Local `list_bots {}` (without `machine`) is always `PhoneFramePolicy::LocalUiOnly` on paired
    /// phone Pen sockets (`crates/goat2-host-ws/src/ws/phone_policy.rs:178`); local host bots arrive
    /// over `subscribe_cards` (`bot_changed` / `bot_removed` / `cards_caught_up`). This scheduler
    /// therefore never dispatches local `list_bots {}` RPCs and only hydrates valid remote Pool Hub
    /// bots (`list_bots { "machine": ... }`, exempted in `phone.rs:964-969`).
    func enqueueBotHydration(
        envIDs: [String],
        fromConnect: Bool,
        completionSignal: SingleShotSignal? = nil
    ) -> Bool {
        _ = fromConnect
        guard !envIDs.isEmpty else { return false }
        pruneStaleRemotePoolBots()
        guard hasRemotePoolHubBotsToFetch() else { return false }
        return scheduleRemotePoolHubBotHydrationInBackground(completionSignal: completionSignal)
    }

    func scheduleRemotePoolHubBotHydrationInBackground() {
        _ = scheduleRemotePoolHubBotHydrationInBackground(completionSignal: nil)
    }

    private func scheduleRemotePoolHubBotHydrationInBackground(
        completionSignal: SingleShotSignal?
    ) -> Bool {
        let shouldFetchPoolHub: Bool = lock.withLock {
            guard !remotePoolBotsRefreshInFlight else { return false }
            remotePoolBotsRefreshInFlight = true
            return true
        }
        guard shouldFetchPoolHub else { return false }
        Task.detached(priority: .utility) { [weak self] in
            defer { completionSignal?.signal() }
            guard let self else { return }
            defer { self.lock.withLock { self.remotePoolBotsRefreshInFlight = false } }
            let changed = await self.fetchRemotePoolHubBotsIfNeeded()
            if changed {
                self.notifyWorkspaceChanged()
            }
        }
        return true
    }

    func scheduleBackgroundBotHydrationIfNeeded() async {
        // Local `list_bots {}` without `machine` is `LocalUiOnly` on paired phone sockets (`P0-23`);
        // local bots arrive via `subscribe_cards` (`bot_changed` / `bot_removed`). Only fetch remote
        // Pool Hub bots (`list_bots { machine }`, exempted in `phone.rs:841-846`).
        var hydrationTasks: [Task<Void, Never>] = []
        // Always prune stale remote Pool Hub bots synchronously before snapshotting so clearing
        // `poolOwner` immediately drops phantom bots, then hydrate any new remote Pool Hub revision
        // with a short non-blocking grace window (instant on fast/local hubs, backgrounded if slow).
        pruneStaleRemotePoolBots()
        let hasPendingRemotePoolHub = hasRemotePoolHubBotsToFetch()
        if hasPendingRemotePoolHub {
            let shouldFetchPoolHub: Bool = lock.withLock {
                guard !remotePoolBotsRefreshInFlight else { return false }
                remotePoolBotsRefreshInFlight = true
                return true
            }
            if shouldFetchPoolHub {
                let poolTask = Task.detached(priority: .utility) { [weak self] in
                    guard let self else { return }
                    defer { self.lock.withLock { self.remotePoolBotsRefreshInFlight = false } }
                    let changed = await self.fetchRemotePoolHubBotsIfNeeded()
                    if changed {
                        self.notifyWorkspaceChanged()
                    }
                }
                hydrationTasks.append(poolTask)
            }
        }
        if !hydrationTasks.isEmpty {
            let pendingTasks = hydrationTasks
            let graceNs = lock.withLock { botHydrationGraceNanoseconds }
            let signal = SingleShotSignal()
            // True non-blocking race: returns as soon as either all fast/LAN hydration tasks finish
            // or the grace timer expires, while slow WAN RPCs continue in background and notify on completion.
            let timerTask = Task.detached(priority: .utility) {
                if graceNs > 0 {
                    try? await Task.sleep(nanoseconds: graceNs)
                }
                signal.signal()
            }
            Task.detached(priority: .utility) {
                for task in pendingTasks {
                    await task.value
                }
                timerTask.cancel()
                signal.signal()
            }
            await withTaskCancellationHandler {
                await signal.wait()
            } onCancel: {
                timerTask.cancel()
                signal.signal()
            }
        }
    }

    // MARK: - Extended Runtime Frame Forwarding (`P0-10`, `P0-11`)

    func forwardExtendedRuntimeFrames(
        environmentID: String,
        rawJSON: String,
        preParsedRoot: [String: Any]? = nil
    ) {
        guard let root = preParsedRoot ?? LiveGoatCoreClientProjections.parseJSONObject(rawJSON),
              let frameType = root["type"] as? String else {
            return
        }
        switch frameType {
        case "thread_caught_up":
            frames.botSettings.runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
            if let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !rawThreadID.isEmpty,
               let folded = root["foldedTurns"] as? [[String: Any]], !folded.isEmpty {
                let targetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let resolvedEnv = (targetEnv?.isEmpty == false ? targetEnv! : environmentID)
                let scoped = HostScopedThreadID.format(environmentID: resolvedEnv, threadID: rawThreadID)
                historyPages.recordFoldedTurns(scopedThreadID: scoped, foldedTurns: folded)
                if let remoteNode = targetEnv, !remoteNode.isEmpty, remoteNode != environmentID {
                    let remoteScoped = HostScopedThreadID.format(
                        environmentID: environmentID,
                        threadID: "goat2-remote:\(remoteNode):\(rawThreadID)"
                    )
                    historyPages.recordFoldedTurns(scopedThreadID: remoteScoped, foldedTurns: folded)
                }
            }
        case "item_started", "pull_request_changed", "pull_request_refreshes":
            frames.botSettings.runtimeStore.handleFrame(frameType, root: root, environmentID: environmentID)
        default:
            break
        }
    }
}
