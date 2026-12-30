import Foundation

/// Multi-tab close, personal-PC-tab closability, and safe View-Mode URL helpers for `RemoteBrowserViewModel`.
extension RemoteBrowserViewModel {
    /// All currently open agent-owned tabs that can be closed from this phone.
    public var agentTabs: [RemoteBrowserTab] {
        tabs.filter { $0.owner == .agent }
    }

    /// Closability state of the currently active tab (`PHIL-04`: distinguishes `.blockedPersonalPcTab` from `.unavailable`).
    public var activeTabClosability: RemoteBrowserTabClosability {
        closability(for: activeTabId)
    }

    /// Closability state of any tab ID in the current session.
    public func closability(for tabId: String?) -> RemoteBrowserTabClosability {
        RemoteBrowserTabClosability.resolve(
            surface: surface,
            isLive: loadState == .live,
            capabilities: capabilities,
            liveAccess: liveAccess,
            tabId: tabId,
            tabs: tabs,
            ownersReady: tabsLoaded,
            unavailableReason: unavailableReason
        )
    }

    /// Unified 1:1 Tabs Sheet button visibility on browser surface (never hides for a single personal PC tab).
    public var showsTabsSheetTrigger: Bool {
        surface == .browser && (!tabs.isEmpty || canOpenPage || canCloseActiveTab)
    }

    /// Address input field is interactive and shown only in Direct Control or when opening a new/first tab.
    /// Keeps `showsAddressBar` capability flag intact for existing ViewModel tests.
    public var showsInteractiveAddressBar: Bool {
        showsAddressBar && (hasControlLease || opensNewTab)
    }

    /// Best known URL for the active tab: host-supplied `tab.url` first, else locally navigated URL
    /// (invalidated whenever Back/Forward/click/agent step runs so View Mode never shows a stale URL).
    public var activeTabKnownURL: String? {
        guard surface == .browser, let tabId = activeTabId else { return nil }
        if let tabURL = tabs.first(where: { $0.id == tabId })?.url?.trimmingCharacters(in: .whitespacesAndNewlines),
           !tabURL.isEmpty {
            return tabURL
        }
        return knownURLsByTabId[tabId]
    }

    /// Safe host[:port] pill text for View Mode, or nil when unknown (`PHIL-02` silent).
    public var activeTabDisplayHost: String? {
        RemoteBrowserHostURL.displayHost(from: activeTabKnownURL)
    }

    func recordKnownURL(_ url: String, for tabId: String?) {
        guard let tabId, !tabId.isEmpty else { return }
        knownURLsByTabId[tabId] = url
    }

    func invalidateKnownURL(for tabId: String?) {
        guard let tabId else { return }
        knownURLsByTabId[tabId] = nil
    }

    /// Closes every agent-owned tab sequentially via `live_view_close_tab`, skipping personal PC tabs cleanly.
    /// Returns the number of tabs closed; reports an honest error message if any close fails and never sets
    /// `closedLastTab` while any tab remains open.
    @discardableResult
    public func closeAllAgentTabs() async -> Int {
        guard surface == .browser, loadState == .live, !isClosingTab,
              capabilities.canOperate, capabilities.liveControl, liveAccess == .watchAndControl,
              unavailableReason != .disconnected else {
            return 0
        }
        let targets = agentTabs.map(\.id)
        guard !targets.isEmpty else { return 0 }
        isClosingTab = true
        errorMessage = nil
        defer { isClosingTab = false }

        var closedCount = 0
        var failedCount = 0
        var lastError: String?

        for tabId in targets {
            do {
                try await service.closeTab(threadId: threadId, tabId: tabId)
                closedCount += 1
                if activeLease?.tabId == tabId { activeLease = nil }
                pendingReleases[Self.releaseKey(tabId)] = nil
                if openedTabId == tabId { openedTabId = nil }
                knownURLsByTabId[tabId] = nil
                tabs.removeAll { $0.id == tabId }
            } catch {
                failedCount += 1
                lastError = RemoteBrowserL10n.closeTabFailed(error: error)
            }
        }

        let nextActive = RemoteBrowserTabs.resolveActive(tabs, selected: activeTabId)
        if nextActive != activeTabId {
            changeActiveTab(to: nextActive)
        }
        if failedCount > 0 {
            errorMessage = lastError ?? RemoteBrowserL10n.string(.closeTabFailed)
        }
        closedLastTab = tabs.isEmpty && failedCount == 0
        log("close all agent tabs: closed=\(closedCount) failed=\(failedCount)")
        return closedCount
    }
}
