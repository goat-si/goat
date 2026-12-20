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

    /// Shared cap-3 / 10s-cooldown bot hydration scheduler used by connect-triggered
    /// `refreshBotsAsync` so 21-host connects never fire 21 concurrent `list_bots` RPCs.
    func enqueueBotHydration(
        envIDs: [String],
        fromConnect: Bool,
        completionSignal: SingleShotSignal? = nil
    ) -> Bool {
        guard !envIDs.isEmpty else { return false }
        let now = Date()
        // Check live/cached bot presence OUTSIDE `self.lock` (never parse JSON under lock).
        let cachedRawByEnv: [String: String] = lock.withLock {
            var map: [String: String] = [:]
            for envID in envIDs {
                if let raw = cachedBotsRawJSONByEnv[envID] { map[envID] = raw }
            }
            return map
        }
        var filtered: [String] = []
        for envID in envIDs {
            let botSnap = frames.botSettings.snapshot(for: envID)
            let hasLiveCardBots = botSnap.botsSnapshotReady || !botSnap.botsByID.isEmpty
            if hasLiveCardBots { continue }
            if !fromConnect, let raw = cachedRawByEnv[envID],
               !frames.parsedBotBundle(bundleKey: "env:\(envID)", rawJSON: raw).isEmpty {
                continue
            }
            filtered.append(envID)
        }
        guard !filtered.isEmpty else { return false }

        let (startedItems, didEnqueue): ([BotRefreshQueueItem], Bool) = lock.withLock {
            let activeID = activeMachineID
            var enqueuedOrAttached = false
            for envID in filtered {
                guard socketIDByEnv[envID] != nil else { continue }
                let isActiveHost = (envID == activeID)
                if fromConnect {
                    guard !connectBotsRefreshInFlightByEnv.contains(envID),
                          !botsRefreshInFlightByEnv.contains(envID) else { continue }
                    if let lastAttempt = connectBotsRefreshLastAttemptByEnv[envID] ?? botsRefreshLastAttemptByEnv[envID],
                       now.timeIntervalSince(lastAttempt) < Self.botRefreshCooldownSeconds {
                        continue
                    }
                    connectBotsRefreshInFlightByEnv.insert(envID)
                    connectBotsRefreshLastAttemptByEnv[envID] = now
                } else {
                    if let queuedIdx = botRefreshPendingQueue.firstIndex(where: { $0.envID == envID }) {
                        if let completionSignal {
                            botRefreshPendingQueue[queuedIdx].completions.append(completionSignal)
                        }
                        if isActiveHost && queuedIdx > 0 {
                            let prioritized = botRefreshPendingQueue.remove(at: queuedIdx)
                            botRefreshPendingQueue.insert(prioritized, at: 0)
                        }
                        enqueuedOrAttached = true
                        continue
                    }
                    guard !botsRefreshInFlightByEnv.contains(envID) else { continue }
                    if let lastAttempt = botsRefreshLastAttemptByEnv[envID],
                       now.timeIntervalSince(lastAttempt) < Self.botRefreshCooldownSeconds {
                        continue
                    }
                    botsRefreshInFlightByEnv.insert(envID)
                    botsRefreshLastAttemptByEnv[envID] = now
                }
                let nextGen = (botsCacheGenerationByEnv[envID] ?? 0) &+ 1
                botsCacheGenerationByEnv[envID] = nextGen
                let item = BotRefreshQueueItem(
                    envID: envID,
                    gen: nextGen,
                    fromConnect: fromConnect,
                    completions: completionSignal.map { [$0] } ?? []
                )
                if isActiveHost {
                    botRefreshPendingQueue.insert(item, at: 0)
                } else {
                    botRefreshPendingQueue.append(item)
                }
                enqueuedOrAttached = true
            }
            guard enqueuedOrAttached else { return ([], false) }
            return (dequeueBotRefreshItemsLocked(), true)
        }
        for item in startedItems {
            launchBotRefreshWorker(item)
        }
        return didEnqueue
    }

    private func dequeueBotRefreshItemsLocked() -> [BotRefreshQueueItem] {
        var ready: [BotRefreshQueueItem] = []
        while botRefreshActiveCount < Self.maxConcurrentBotRefreshes, !botRefreshPendingQueue.isEmpty {
            let next = botRefreshPendingQueue.removeFirst()
            botRefreshActiveCount += 1
            ready.append(next)
        }
        return ready
    }

    private func launchBotRefreshWorker(_ item: BotRefreshQueueItem) {
        Task.detached(priority: .utility) { [weak self] in
            guard let self else {
                for sig in item.completions { sig.signal() }
                return
            }
            let raw = try? await self.performCanonicalRPC(
                environmentID: item.envID,
                method: "list_bots",
                paramsJSON: "{}",
                clientRequestID: UUID().uuidString,
                timeoutMs: 3_000
            )
            let (updated, nextItems) = self.lock.withLock { () -> (Bool, [BotRefreshQueueItem]) in
                if item.fromConnect {
                    self.connectBotsRefreshInFlightByEnv.remove(item.envID)
                    if let raw, raw.contains("\"bots\"") {
                        self.botsRefreshLastAttemptByEnv[item.envID] = Date()
                    } else if raw == nil {
                        self.botsRefreshLastAttemptByEnv[item.envID] = Date()
                    }
                } else {
                    self.botsRefreshInFlightByEnv.remove(item.envID)
                }
                var didUpdate = false
                if let raw, self.botsCacheGenerationByEnv[item.envID] == item.gen {
                    self.cachedBotsRawJSONByEnv[item.envID] = raw
                    didUpdate = true
                }
                self.botRefreshActiveCount = max(0, self.botRefreshActiveCount - 1)
                let more = self.dequeueBotRefreshItemsLocked()
                return (didUpdate, more)
            }
            if updated {
                self.notifyWorkspaceChanged()
            }
            for sig in item.completions { sig.signal() }
            for nextItem in nextItems {
                self.launchBotRefreshWorker(nextItem)
            }
        }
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
