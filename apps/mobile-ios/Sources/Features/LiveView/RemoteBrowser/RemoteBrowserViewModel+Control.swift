import Foundation

/// Take, release and Stop for the remote browser: a port of the useGoat2LiveView.ts control queue and
/// liveViewControlQueue.ts. Operations run one at a time; a release that fails is kept, retried with backoff
/// (250 ms doubling to 5 s) and blocks the next take; only a closed session clears it.
extension RemoteBrowserViewModel {
    public static let stopReason = "Browser control stop requested from mobile live view"
    public static let browserStoppedMessage = "Browser control stopped. The conversation keeps going. Resume on desktop."

    @discardableResult
    public func takeControl() async -> Bool {
        guard loadState == .live, isForeground, !(surface == .desktop && browserStoppedNotice != nil) else {
            errorMessage = RemoteBrowserL10n.string(.notActive)
            return false
        }
        guard capabilities.canOperate else {
            errorMessage = RemoteBrowserL10n.string(.noPermission)
            return false
        }
        guard capabilities.liveControl else {
            errorMessage = RemoteBrowserL10n.string(.cannotControl)
            return false
        }
        guard !controlInFlight, !isHandingBack else {
            errorMessage = RemoteBrowserL10n.string(.controlInProgress)
            return false
        }
        let takeTargetEpoch = targetEpoch
        controlEpoch += 1
        let takeControlEpoch = controlEpoch
        let tab = activeTabId
        controlInFlight = true
        isControlBusy = true
        errorMessage = nil
        let granted = await enqueueControl { [self] in
            guard targetEpoch == takeTargetEpoch, controlEpoch == takeControlEpoch else { return false }
            if !pendingReleases.isEmpty {
                let reconciled = await reconcilePendingReleases()
                if !reconciled {
                    scheduleReconcile()
                    if targetEpoch == takeTargetEpoch, controlEpoch == takeControlEpoch {
                        errorMessage = pendingReleases.values.first ?? RemoteBrowserL10n.string(.releaseFailed)
                    }
                    return false
                }
                guard targetEpoch == takeTargetEpoch, controlEpoch == takeControlEpoch else { return false }
            }
            do {
                let state = try await service.takeControl(surface: surface, threadId: threadId, tabId: tab)
                let isGrant = state?.controller == .you
                let resolvedTab = state?.tabId ?? tab
                guard targetEpoch == takeTargetEpoch, controlEpoch == takeControlEpoch else {
                    // Stop, a tab switch or the background arrived while the take was in flight: hand the
                    // grant straight back inside this same queue slot.
                    if isGrant { await releaseOrRecord(tabId: resolvedTab) }
                    return false
                }
                if isGrant {
                    activeLease = (takeTargetEpoch, resolvedTab)
                    inputLatchedOff = false
                    browserStoppedNotice = nil
                }
                if let state { control = state }
                log("take control: \(isGrant ? "granted" : "refused")")
                return isGrant && state?.canOperate == true
            } catch {
                if targetEpoch == takeTargetEpoch, controlEpoch == takeControlEpoch {
                    errorMessage = Self.message(for: error, fallback: RemoteBrowserL10n.string(.takeFailed))
                }
                log("take control failed: \(Self.message(for: error, fallback: "unknown"))")
                return false
            }
        }
        if targetEpoch == takeTargetEpoch, controlEpoch == takeControlEpoch {
            controlInFlight = false
            isControlBusy = false
        }
        return granted
    }

    @discardableResult
    public func releaseControl() async -> Bool {
        let releaseTargetEpoch = targetEpoch
        controlEpoch += 1
        let releaseControlEpoch = controlEpoch
        let leaseTab = activeLease?.epoch == releaseTargetEpoch ? activeLease?.tabId : activeTabId
        controlInFlight = true
        isControlBusy = true
        errorMessage = nil
        let released = await enqueueControl { [self] in
            let fresh = { self.targetEpoch == releaseTargetEpoch && self.controlEpoch == releaseControlEpoch }
            do {
                let state = try await service.releaseControl(surface: surface, threadId: threadId, tabId: leaseTab)
                pendingReleases[Self.releaseKey(leaseTab)] = nil
                if activeLease?.epoch == releaseTargetEpoch { activeLease = nil }
                let reconciled = pendingReleases.isEmpty ? true : await reconcilePendingReleases()
                if fresh() {
                    control = state
                    if !reconciled { errorMessage = pendingReleases.values.first ?? RemoteBrowserL10n.string(.releaseFailed) }
                }
                log("release control")
                return reconciled
            } catch {
                recordReleaseFailure(error, tabId: leaseTab)
                if fresh() { errorMessage = Self.message(for: error, fallback: RemoteBrowserL10n.string(.releaseFailed)) }
                return false
            }
        }
        if targetEpoch == releaseTargetEpoch, controlEpoch == releaseControlEpoch {
            controlInFlight = false
            isControlBusy = false
        }
        return released
    }

    /// Stop browser control: input is latched off before anything else, any pending take is invalidated, the
    /// lease is released beside the stop request (never ahead of it), and the page stays on screen.
    public func emergencyStop() async {
        guard !isStopping, capabilities.computerUseStop, capabilities.canOperate else { return }
        isStopping = true
        inputLatchedOff = true
        errorMessage = nil
        resumeFeedbackMessage = nil
        controlEpoch += 1
        controlInFlight = false
        isControlBusy = false
        interactionEpoch += 1
        let lease = activeLease?.epoch == targetEpoch ? activeLease : nil
        activeLease = nil
        let releaseTask = Task { [self] () -> Bool in
            guard let lease else {
                return pendingReleases.isEmpty ? true : await enqueueControl { await self.reconcilePendingReleases() }
            }
            return await enqueueControl { await self.releaseOrRecord(tabId: lease.tabId) }
        }
        do {
            try await service.stopBrowserControl(surface: surface, threadId: threadId, reason: surface.stopReason)
            browserStoppedNotice = surface == .browser ? Self.browserStoppedMessage : "Computer use stopped"
            log("stop browser control")
            let released = await releaseTask.value
            if !released { errorMessage = RemoteBrowserL10n.string(.stoppedButHeld) }
        } catch {
            errorMessage = Self.message(for: error, fallback: surface.stopFailure)
            log("stop failed: \(Self.message(for: error, fallback: "unknown"))")
        }
        isStopping = false
    }

    /// Resumes computer use / browser control directly in-sheet via `resume_computer_use` (`U-P2-2`),
    /// serialized on `enqueueControl` so it never races in-flight take/release requests.
    @discardableResult
    public func resumeComputerUse() async -> Bool {
        guard isStopped, !isResuming, !isStopping, capabilities.canOperate else { return false }
        let resumeTargetEpoch = targetEpoch
        isResuming = true
        errorMessage = nil
        resumeFeedbackMessage = nil
        let resumed = await enqueueControl { [self] in
            guard targetEpoch == resumeTargetEpoch, isStopped else { return false }
            do {
                try await service.resumeBrowserControl(surface: surface, threadId: threadId)
                guard targetEpoch == resumeTargetEpoch else { return false }
                browserStoppedNotice = nil
                inputLatchedOff = false
                if streamUnavailableReason == .stopped {
                    streamUnavailableReason = nil
                }
                if frame == nil, loadState == .live {
                    retarget()
                }
                resumeFeedbackMessage = RemoteBrowserL10n.resumedFeedback(surface: surface)
                log("resume computer use")
                return true
            } catch {
                if targetEpoch == resumeTargetEpoch {
                    errorMessage = RemoteBrowserL10n.resumeFailed(surface: surface, error: error)
                }
                log("resume failed: \(Self.message(for: error, fallback: "unknown"))")
                return false
            }
        }
        isResuming = false
        return resumed
    }

    /// Closes the currently selected browser tab via `live_view_close_tab` (`U-P0-4`).
    @discardableResult
    public func closeActiveTab() async -> Bool {
        guard let tabId = activeTabId else { return false }
        guard await closeTab(tabId) else { return false }
        closedLastTab = tabs.isEmpty
        return true
    }

    /// Closes one host-served browser tab via `live_view_close_tab` (`U-P0-4`).
    @discardableResult
    public func closeTab(_ tabId: String) async -> Bool {
        let trimmedTab = tabId.trimmingCharacters(in: .whitespacesAndNewlines)
        let listed = tabs.contains { $0.id == trimmedTab }
        let matchesKnownTab = listed || (!tabsLoaded && trimmedTab == activeTabId)
        guard !trimmedTab.isEmpty, !isClosingTab, matchesKnownTab, closability(for: trimmedTab).isClosable else {
            return false
        }
        isClosingTab = true
        errorMessage = nil
        defer { isClosingTab = false }
        do {
            try await service.closeTab(threadId: threadId, tabId: trimmedTab)
            if activeLease?.tabId == trimmedTab {
                activeLease = nil
            }
            pendingReleases[Self.releaseKey(trimmedTab)] = nil
            if openedTabId == trimmedTab { openedTabId = nil }
            knownURLsByTabId[trimmedTab] = nil
            tabs.removeAll { $0.id == trimmedTab }
            let nextActive = RemoteBrowserTabs.resolveActive(tabs, selected: activeTabId == trimmedTab ? nil : activeTabId)
            if nextActive != activeTabId {
                changeActiveTab(to: nextActive)
            }
            log("close browser tab")
            return true
        } catch {
            errorMessage = RemoteBrowserL10n.closeTabFailed(error: error)
            log("close tab failed: \(Self.message(for: error, fallback: "unknown"))")
            return false
        }
    }

    func enqueueControl<T: Sendable>(_ operation: @escaping @MainActor () async -> T) async -> T {
        await startControl(operation).value
    }

    /// Takes its place in the queue at once.
    @discardableResult
    func startControl<T: Sendable>(_ operation: @escaping @MainActor () async -> T) -> Task<T, Never> {
        let previous = controlTail
        let task = Task { @MainActor in
            await previous?.value
            return await operation()
        }
        controlTail = Task { _ = await task.value }
        return task
    }

    /// Releases once, retries once, then records the lease for background reconciliation.
    @discardableResult
    func releaseOrRecord(tabId: String?) async -> Bool {
        for attempt in 0..<2 {
            do {
                let state = try await service.releaseControl(surface: surface, threadId: threadId, tabId: tabId)
                pendingReleases[Self.releaseKey(tabId)] = nil
                if let state, state.tabId == activeTabId { control = state }
                return true
            } catch {
                if Self.isSessionClosed(error) {
                    pendingReleases.removeAll()
                    return true
                }
                if attempt == 1 { recordReleaseFailure(error, tabId: tabId) }
            }
        }
        return false
    }

    func recordReleaseFailure(_ error: any Error, tabId: String?) {
        if Self.isSessionClosed(error) {
            pendingReleases.removeAll()
            return
        }
        pendingReleases[Self.releaseKey(tabId)] = Self.message(for: error, fallback: RemoteBrowserL10n.string(.releaseFailed))
        log("release failed; will retry")
        scheduleReconcile()
    }

    func reconcilePendingReleases() async -> Bool {
        for key in pendingReleases.keys.sorted() {
            do {
                _ = try await service.releaseControl(surface: surface, threadId: threadId, tabId: key.isEmpty ? nil : key)
                pendingReleases[key] = nil
            } catch {
                if Self.isSessionClosed(error) {
                    pendingReleases.removeAll()
                    return true
                }
                pendingReleases[key] = Self.message(for: error, fallback: RemoteBrowserL10n.string(.releaseFailed))
            }
        }
        return pendingReleases.isEmpty
    }

    /// Background retries 250 ms, 500 ms, 1 s, 2 s, 4 s, then every 5 s until the host confirms.
    func scheduleReconcile() {
        guard reconcileTask == nil, !pendingReleases.isEmpty else { return }
        reconcileTask = Task { [weak self] in
            var attempt = 0
            while let self, !self.pendingReleases.isEmpty, !Task.isCancelled {
                let delay = min(250 * (1 << UInt64(min(attempt, 5))), 5_000)
                await self.sleep(UInt64(delay))
                attempt = min(attempt + 1, 5)
                let done = await self.enqueueControl { await self.reconcilePendingReleases() }
                if done { break }
            }
            self?.reconcileTask = nil
        }
    }

    func releaseLeaseForTargetChange() {
        guard let lease = activeLease, lease.epoch == targetEpoch else { return }
        activeLease = nil
        startControl { await self.releaseOrRecord(tabId: lease.tabId) }
    }
}
