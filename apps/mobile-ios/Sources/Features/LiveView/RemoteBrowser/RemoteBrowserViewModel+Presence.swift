import Foundation

/// What the screen shows follows from what is open now: controls appear only when they can act (docs AUDIT_CLOSED_TAB_UX section 5).
extension RemoteBrowserViewModel {
    /// A page or window is open here, also while a privacy curtain hides its picture.
    public var hasLiveItem: Bool {
        guard loadState == .live else { return false }
        if frame != nil { return true }
        switch unavailableReason {
        case .privacyCurtain, .personInControl, .screenRecordingNotGranted, .appNotApproved: return true
        case nil, .loadFailed: return surface == .browser && activeTabId != nil
        default: return false
        }
    }

    /// Nothing is open, and nothing went wrong.
    public var showsEmptyState: Bool {
        guard loadState == .live, frame == nil else { return false }
        switch unavailableReason {
        case .tabClosed, .waitingForTab: return surface == .desktop || tabs.isEmpty
        default: return false
        }
    }

    /// History, Stop and Take control. A closed, missing or finished item leaves nothing for them to act on.
    public var showsDockControls: Bool {
        switch unavailableReason {
        case .tabClosed, .waitingForTab, .finished: false
        default: true
        }
    }

    public var showsDock: Bool {
        showsAddressBar || showsDockControls || errorMessage != nil || isStopped
    }

    /// Stop acts on all agent control of the computer, so it needs something open here and an agent that is using it.
    public var showsStop: Bool {
        loadState == .live && capabilities.computerUseStop && capabilities.canOperate
            && hasLiveItem && agentActivity.stepRunning && !isStopped
    }

    /// Agent control of this computer is stopped: from this phone, or as the computer reports. A run that ended is not a stop.
    public var isStopped: Bool {
        browserStoppedNotice != nil || agentActivity.emergencyStopped == true
    }

    func startAgentActivity() {
        activityTask?.cancel()
        let updates = service.agentActivity(threadId: threadId)
        activityTask = Task { [weak self] in
            for await next in updates {
                guard let self, !Task.isCancelled else { return }
                self.applyAgentActivity(next)
            }
        }
    }

    private func applyAgentActivity(_ next: RemoteBrowserAgentActivity) {
        let resumedThere = agentActivity.emergencyStopped == true && next.emergencyStopped == false
        if next.stepRunning != agentActivity.stepRunning {
            invalidateKnownURL(for: activeTabId)
        }
        agentActivity = next
        guard resumedThere, browserStoppedNotice != nil else { return }
        browserStoppedNotice = nil
        inputLatchedOff = false
        if frame == nil, loadState == .live { retarget() }
    }
}
