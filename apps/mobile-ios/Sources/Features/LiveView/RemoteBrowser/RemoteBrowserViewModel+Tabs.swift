import Foundation

/// New tabs and the first page of a thread (RemoteBrowserLiveView.tsx handleNewTabClick and showEmptyOpenForm). The host opens
/// a tab for a phone that may control its browser, without a lease on any other tab (live_control/navigate.rs).
extension RemoteBrowserViewModel {
    /// This phone may open pages here.
    public var canOpenPage: Bool { showsAddressBar && unavailableReason != .disconnected }

    /// The thread has no tab, so the screen asks for a page instead of showing a picture.
    public var showsOpenPage: Bool { canOpenPage && showsEmptyState }

    /// What the address field does now: open a tab, or move the tab on screen.
    public var opensNewTab: Bool { canOpenPage && (newTabRequested || tabs.isEmpty) }

    public var canEditAddress: Bool { (hasControlLease || opensNewTab) && !isNavigating }

    /// New tab: clears the address field and makes its next address open in a tab of its own.
    public func requestNewTab() {
        guard canOpenPage else { return }
        newTabRequested = true
        addressDraft = ""
        addressError = nil
    }

    public func cancelNewTab() {
        guard newTabRequested else { return }
        tabChoices += 1
        newTabRequested = false
        addressDraft = ""
        addressError = nil
    }

    /// Go in the address field.
    public func submitAddress() async {
        if opensNewTab { await openPage() } else { await navigate() }
    }

    func openPage() async {
        guard canOpenPage, !isNavigating else {
            blockedActionCount += 1
            return
        }
        let url: String
        switch RemoteBrowserAddress.parse(addressDraft) {
        case let .failure(failure):
            addressError = failure.message
            return
        case let .success(normalized):
            url = normalized
        }
        addressDraft = url
        addressError = nil
        errorMessage = nil
        navigationGeneration += 1
        let generation = navigationGeneration
        let choices = tabChoices
        isNavigating = true
        log("open tab \(RemoteBrowserRedactor.redactURL(url))")
        do {
            let state = try await service.openTab(threadId: threadId, url: url)
            guard generation == navigationGeneration else { return }
            isNavigating = false
            // A person who moved to another tab in the meantime stays there. The new tab is in the list. A reconnect, a trip to the
            // background or a tab list that arrives late is not a choice.
            guard loadState != .idle, choices == tabChoices else { return }
            newTabRequested = false
            addressDraft = ""
            if let opened = state?.tabId {
                recordKnownURL(url, for: opened)
                follow(openedTab: opened)
            }
        } catch {
            guard generation == navigationGeneration else { return }
            isNavigating = false
            guard loadState != .idle else { return }
            errorMessage = Self.message(for: error, fallback: RemoteBrowserL10n.string(.openFailed))
            log("open tab failed: \(Self.message(for: error, fallback: "unknown"))")
        }
    }

    /// Opens the address the screen was opened for. Where this phone may not open pages, the screen says so.
    func openInitialPage() async {
        // Offline it waits. The load after the reconnect opens it.
        guard loadState == .live, tabsLoaded, unavailableReason != .disconnected, let page = initialPage else { return }
        initialPage = nil
        guard canOpenPage else {
            errorMessage = RemoteBrowserL10n.string(.openFailed)
            return
        }
        requestNewTab()
        addressDraft = page
        await openPage()
    }

    /// Shows a tab the host just opened. The tab list can still be the one from before it, so the tab is kept until the list
    /// names it.
    func follow(openedTab id: String) {
        if !tabs.contains(where: { $0.id == id }) {
            openedTabId = id
            tabs = RemoteBrowserTabs.sorted(tabs + [RemoteBrowserTab(id: id, owner: .agent)])
        }
        selectTab(id)
    }

    /// The host's tab list, with the tab this phone just opened and still shows while the list does not have it yet.
    func includingOpenedTab(_ next: [RemoteBrowserTab]) -> [RemoteBrowserTab] {
        guard let openedTabId else { return next }
        if openedTabId != activeTabId || next.contains(where: { $0.id == openedTabId }) {
            self.openedTabId = nil
            return next
        }
        return next + [RemoteBrowserTab(id: openedTabId, owner: .agent)]
    }
}
