import CoreGraphics
import Foundation
import ImageIO
import Observation

/// MainActor state for the native remote browser live view: a port of useGoat2LiveView.ts plus the
/// Goat2LiveViewScreen gating in BrowserPreviewRouteScreen.tsx (origin/goat2 apps/mobile/src/features/browser).
///
/// Safety rules:
/// - Input reaches the host only while this phone holds the tab's lease (controller "you", canOperate), the
///   picture is live (no privacy curtain or other unavailable reason), the app is not in the background and Stop
///   has not been pressed. The gate is checked when an action is queued and again right before it is sent.
/// - One click is one action: once its mouse-down is sent, its mouse-up always follows to the same tab, so a
///   tab switch, Stop or curtain never leaves a remote button held down.
/// - Take and release run one at a time (RemoteBrowserViewModel+Control.swift).
/// - Frames are bound to their subscription; a switched tab never flashes the previous tab's picture.
/// - Diagnostics never hold a page path, query, typed text or token.
@Observable
@MainActor
public final class RemoteBrowserViewModel {
    public enum LoadState: Equatable, Sendable {
        case idle
        case loading
        case live
        case failed(String)
    }

    public static let diagnosticsLimit = 50

    public let threadId: String
    public let surface: RemoteBrowserSurface
    /// Names the machine in the Stop disclosure for a remote thread; nil means this machine.
    public let remoteMachineName: String?

    public internal(set) var loadState: LoadState = .idle
    public internal(set) var capabilities = RemoteBrowserCapabilities(wire: [])
    public internal(set) var liveAccess: RemoteBrowserLiveAccess = .watchAndControl
    public internal(set) var tabs: [RemoteBrowserTab] = []
    public internal(set) var activeTabId: String?
    public internal(set) var frame: RemoteBrowserFrame?
    public internal(set) var frameImage: CGImage?
    public internal(set) var control: RemoteBrowserControlState?
    public internal(set) var agentActivity = RemoteBrowserAgentActivity()
    public internal(set) var isControlBusy = false
    public internal(set) var isStopping = false
    /// Control goes back for good while the agent hears that its step is done.
    var isHandingBack = false
    public internal(set) var isResuming = false
    public internal(set) var isClosingTab = false
    /// This phone closed the last tab, so the screen returns to the thread.
    public internal(set) var closedLastTab = false
    public internal(set) var isNavigating = false
    public internal(set) var isForeground = true
    public internal(set) var browserStoppedNotice: String?
    public internal(set) var resumeFeedbackMessage: String?
    public internal(set) var errorMessage: String?
    public internal(set) var addressError: String?
    public var addressDraft = "" {
        didSet {
            if addressDraft != oldValue, addressError != nil { addressError = nil }
        }
    }
    /// Locally navigated URLs keyed by tabId; invalidated on back/forward/click/agent steps so View Mode never shows stale URLs.
    public internal(set) var knownURLsByTabId: [String: String] = [:]

    public var textDraft = ""
    /// Unsent text at the start of the field, so the next one that fails goes behind it.
    @ObservationIgnored var returnedText = ""
    public internal(set) var diagnostics: [String] = []
    public internal(set) var blockedActionCount = 0
    public internal(set) var droppedStaleFrameCount = 0
    public internal(set) var lastDispatchedActionSeq = 0
    /// Bumps whenever the target, stop, curtain or lease changes so the viewport forgets a touch in progress.
    public internal(set) var interactionEpoch = 0

    var tabsLoaded = false
    var newTabRequested = false
    /// Counts the times a person picked a tab or gave up a new one, so a tab the host selects is never taken for their choice.
    @ObservationIgnored var tabChoices = 0
    /// The address this screen was opened for. It is opened once, by the first load that finishes.
    @ObservationIgnored var initialPage: String?
    /// A tab this phone opened that the host's tab list does not name yet (RemoteBrowserViewModel+Tabs.swift).
    @ObservationIgnored var openedTabId: String?
    var streamUnavailableReason: RemoteBrowserUnavailableReason?
    var inputLatchedOff = false
    var pendingReleases: [String: String] = [:]

    @ObservationIgnored let service: any RemoteBrowserServiceProtocol
    @ObservationIgnored let liveViewStore: RustLiveViewStoreBridge
    @ObservationIgnored var rustSessionID: String?
    @ObservationIgnored let sleep: @Sendable (UInt64) async -> Void
    @ObservationIgnored var targetEpoch = 0
    @ObservationIgnored var controlEpoch = 0
    @ObservationIgnored var frameGeneration = 0
    @ObservationIgnored var navigationGeneration = 0
    @ObservationIgnored var lastFrameSeq: Int?
    @ObservationIgnored var nextActionSeq = 0
    @ObservationIgnored var controlInFlight = false
    @ObservationIgnored var activeLease: (epoch: Int, tabId: String?)?
    @ObservationIgnored var wheelRemainder = (x: 0.0, y: 0.0)
    @ObservationIgnored var frameTask: Task<Void, Never>?
    @ObservationIgnored var controlTask: Task<Void, Never>?
    @ObservationIgnored var tabsTask: Task<Void, Never>?
    @ObservationIgnored var activityTask: Task<Void, Never>?
    @ObservationIgnored var reconcileTask: Task<Void, Never>?
    @ObservationIgnored var inputTail: Task<Void, Never>?
    @ObservationIgnored var controlTail: Task<Void, Never>?
    @ObservationIgnored var sessionTask: Task<Void, Never>?
    @ObservationIgnored var sessionLoadTask: Task<Void, Never>?
    @ObservationIgnored var sessionEpoch = 0
    @ObservationIgnored var lastSessionGeneration: UInt64?
    /// The machine left while the first load was under way, whose answer can still come.
    @ObservationIgnored private var leftDuringFirstLoad = false

    public init(
        service: any RemoteBrowserServiceProtocol,
        threadId: String,
        surface: RemoteBrowserSurface = .browser,
        initialTabId: String? = nil,
        initialPage: String? = nil,
        remoteMachineName: String? = nil,
        sleep: @escaping @Sendable (UInt64) async -> Void = { milliseconds in
            try? await Task.sleep(nanoseconds: milliseconds * 1_000_000)
        }
    ) {
        self.service = service
        self.liveViewStore = RustLiveViewStoreBridge(environmentID: HostScopedThreadID.parse(threadId)?.environmentID ?? "default")
        self.threadId = threadId
        self.surface = surface
        self.activeTabId = initialTabId
        self.initialPage = initialPage
        self.remoteMachineName = remoteMachineName
        self.sleep = sleep
    }

    // MARK: Derived state

    /// Why no picture is shown, or nil while it is live.
    public var unavailableReason: RemoteBrowserUnavailableReason? {
        guard loadState == .live else { return nil }
        if surface == .desktop, browserStoppedNotice != nil { return .stopped }
        if liveAccess == .off { return .liveAccessOff }
        if !capabilities.previewFrames { return .hostUnsupported }
        if frame == nil, agentActivity.emergencyStopped == true { return .stopped }
        // The host says "stopped" when a run ends (goat2-host-cua live_frames). An emergency stop is reported on its own.
        if streamUnavailableReason == .stopped { return .finished }
        if let streamUnavailableReason { return streamUnavailableReason }
        // The list leaves out headless and relayed tabs. While the agent browses, its picture is still to come.
        if surface == .browser, tabsLoaded, tabs.isEmpty, frame == nil, !agentActivity.stepRunning { return .tabClosed }
        return nil
    }

    /// controller "you" with canOperate on this tab.
    public var isInControl: Bool {
        control?.controller == .you && control?.canOperate == true
    }

    /// RN canInteract: the only state in which clicks, scrolls, text, history, reload and addresses are sent.
    public var hasControlLease: Bool {
        loadState == .live
            && isForeground
            && capabilities.liveControl
            && capabilities.canOperate
            && liveAccess == .watchAndControl
            && !inputLatchedOff
            && !isStopping
            && unavailableReason == nil
            && frame != nil
            && isInControl
    }

    public var canTakeControl: Bool {
        loadState == .live
            && capabilities.liveControl
            && capabilities.canOperate
            && liveAccess == .watchAndControl
            && !isControlBusy
            && !isHandingBack
            && !isStopping
            && control?.controller != .anotherViewer
            && !(unavailableReason?.blocksControl ?? false)
    }

    /// RN: Take control is hidden (not dimmed) in view-only live access unless this phone already holds control.
    public var showsTakeControl: Bool { isInControl || liveAccess != .viewOnly }

    /// The address field is offered to a phone that may take control; it works only while in control.
    public var showsAddressBar: Bool {
        surface == .browser && loadState == .live && capabilities.liveControl && capabilities.canOperate && liveAccess == .watchAndControl
    }

    /// The Tabs menu holds New tab and Close tab, so it is there from the first tab on.
    public var showsTabMenu: Bool { surface == .browser && !tabs.isEmpty }

    /// In-sheet Resume button visibility when stopped and this phone can operate (`U-P2-2`).
    public var showsResume: Bool {
        loadState == .live && capabilities.canOperate && unavailableReason != .disconnected && isStopped
    }

    /// Visibility for the Close Tab control (`PHIL-04`: stays stable while closing instead of disappearing).
    /// Backed by the unified `activeTabClosability` truth table (agent tabs, plus unlisted no-list live host tabs).
    public var showsCloseActiveTab: Bool {
        activeTabClosability.isClosable
    }

    static func isAgentTab(_ tabId: String?, in tabs: [RemoteBrowserTab]) -> Bool {
        guard let tabId else { return false }
        return tabs.first { $0.id == tabId }?.owner == .agent
    }

    /// Whether tapping Close Tab is currently enabled (disabled while a close RPC is in flight).
    public var canCloseActiveTab: Bool {
        showsCloseActiveTab && !isClosingTab
    }

    /// True when the centered desktop stopped status view owns the single primary Resume CTA (`PHIL-01`).
    public var showsDesktopStatusResume: Bool {
        surface == .desktop && unavailableReason == .stopped && showsResume
    }

    /// True when the control dock owns the single primary Resume CTA (never duplicates `showsDesktopStatusResume`).
    public var showsDockResume: Bool {
        showsResume && !showsDesktopStatusResume
    }

    public var stopDisclosure: String? {
        guard showsStop else { return nil }
        return RemoteBrowserL10n.stopDisclosure(machineName: remoteMachineName)
    }

    /// Localized browser-stopped notice for the dock (matches in-sheet Resume availability instead of contradicting it).
    public var displayBrowserStoppedNotice: String? {
        guard surface == .browser, browserStoppedNotice != nil else { return nil }
        return RemoteBrowserL10n.browserStoppedNotice(canResume: showsResume)
    }

    public var statusNotice: String? {
        // BrowserPreviewRouteScreen.tsx:163-166,501-507.
        guard showsDockControls else { return nil }
        if loadState == .live, !capabilities.canOperate { return RemoteBrowserL10n.string(.noPermission) }
        if control?.controller == .anotherViewer { return RemoteBrowserL10n.string(.otherViewer) }
        if loadState == .live, !capabilities.liveControl, unavailableReason == nil {
            return RemoteBrowserL10n.string(.controlUnavailable)
        }
        if loadState == .live, liveAccess == .viewOnly { return RemoteBrowserUnavailableReason.liveAccessViewOnly.message(for: surface) }
        return nil
    }

    public var pendingReleaseCount: Int { pendingReleases.count }

    /// The agent's cursor, shown only while this phone is watching.
    public var agentCursor: RemoteBrowserNormalizedPoint? {
        guard !hasControlLease, unavailableReason == nil, let frame, let cursor = frame.cursor,
              frame.cursorPhase != "hidden", frame.cursorPhase != "yielded",
              cursor.x.isFinite, cursor.y.isFinite, (0...1).contains(cursor.x), (0...1).contains(cursor.y)
        else {
            return nil
        }
        return cursor
    }

    public func tabLabel(at index: Int, locale: Locale = .current) -> String {
        String(format: RemoteBrowserL10n.string(.tabLabel, locale: locale), Int64(index + 1))
    }

    // MARK: Lifecycle

    public func load() async {
        if sessionTask == nil {
            let states = service.sessionStates()
            sessionTask = Task { [weak self] in
                for await state in states {
                    guard let self, !Task.isCancelled else { return }
                    self.applySessionState(state)
                }
            }
        }
        sessionEpoch += 1
        await loadForSession(epoch: sessionEpoch)
        await openInitialPage()
    }

    private func loadForSession(epoch: Int) async {
        cancelStreams()
        loadState = .loading
        leftDuringFirstLoad = false
        errorMessage = nil
        do {
            let nextCapabilities = try await service.capabilities()
            let nextLiveAccess = try await service.liveAccess(surface: surface)
            let initial = surface == .browser ? try await service.listTabs(threadId: threadId) : []
            guard epoch == sessionEpoch, !Task.isCancelled else { return }
            capabilities = nextCapabilities
            liveAccess = nextLiveAccess
            tabs = listed(initial)
            tabsLoaded = true
            activeTabId = RemoteBrowserTabs.resolveActive(tabs, selected: activeTabId)
            loadState = .live
            if leftDuringFirstLoad {
                streamUnavailableReason = .disconnected
                return
            }
            if surface == .browser { startTabUpdates() }
            startAgentActivity()
            retarget()
        } catch {
            guard epoch == sessionEpoch, !Task.isCancelled else { return }
            loadState = .failed(Self.message(for: error, fallback: RemoteBrowserUnavailableReason.loadFailed.message))
            log("load failed: \(Self.message(for: error, fallback: "unknown"))")
        }
    }

    private func applySessionState(_ state: RemoteBrowserSessionState) {
        switch state {
        case .disconnected:
            // A browser that never loaded has nothing to show, so it says that the load failed. Its load goes on: an answer
            // that still comes opens the browser, and the next connection loads it again.
            guard tabsLoaded, loadState == .live || loadState == .loading else {
                if loadState == .loading {
                    leftDuringFirstLoad = true
                    loadState = .failed(RemoteBrowserServiceError.disconnected.message)
                }
                return
            }
            sessionEpoch += 1
            sessionLoadTask?.cancel()
            cancelStreams()
            loadState = .live
            streamUnavailableReason = .disconnected
        case let .connected(generation):
            guard lastSessionGeneration != generation else { return }
            lastSessionGeneration = generation
            sessionEpoch += 1
            let epoch = sessionEpoch
            sessionLoadTask?.cancel()
            if !pendingReleases.isEmpty { scheduleReconcile() }
            sessionLoadTask = Task { [weak self] in
                await self?.loadForSession(epoch: epoch)
                guard !Task.isCancelled else { return }
                await self?.openInitialPage()
            }
        }
    }

    /// Leaving the screen: release the lease, stop every stream and drop queued work.
    public func teardown() {
        releaseLeaseForTargetChange()
        cancelStreams()
        inputTail = nil
        controlTail = nil
        sessionEpoch += 1
        sessionTask?.cancel()
        sessionTask = nil
        sessionLoadTask?.cancel()
        sessionLoadTask = nil
        lastSessionGeneration = nil
        loadState = .idle
    }

    /// RN useAppForeground: only the background state drops the picture and gives the lease back; inactive
    /// (Control Center, the app switcher, system prompts) keeps the live view.
    public func setForeground(_ foreground: Bool) {
        guard foreground != isForeground else { return }
        isForeground = foreground
        retarget()
    }

    public func selectTab(_ tabId: String) {
        tabChoices += 1
        guard tabId != activeTabId else { return }
        changeActiveTab(to: tabId)
    }

    // MARK: Streams

    func changeActiveTab(to tabId: String?) {
        activeTabId = tabId
        newTabRequested = false
        // RN remounts the address field per tab (BrowserPreviewRouteScreen.tsx key), so its draft starts empty.
        addressDraft = ""
        addressError = nil
        retarget()
    }

    /// Tab, foreground or load change: drop the picture and control in the same update, hand back the old
    /// lease, and (when live) subscribe to the new target.
    func retarget() {
        releaseLeaseForTargetChange()
        targetEpoch += 1
        controlEpoch += 1
        interactionEpoch += 1
        controlInFlight = false
        isControlBusy = false
        isNavigating = false
        frameGeneration += 1
        lastFrameSeq = nil
        wheelRemainder = (0, 0)
        frame = nil
        frameImage = nil
        streamUnavailableReason = nil
        control = nil
        frameTask?.cancel()
        controlTask?.cancel()
        frameTask = nil
        controlTask = nil
        guard loadState == .live, isForeground, capabilities.previewFrames, liveAccess != .off else { return }
        if let prev = rustSessionID { _ = liveViewStore.closeSession(sessionID: prev) }
        let sid = "\(surface == .browser ? "browser" : "desktop"):\(threadId):\(activeTabId ?? "main"):\(targetEpoch)"
        rustSessionID = sid
        let mode: RustLiveViewAccessMode = (liveAccess == .viewOnly) ? .viewOnly : .control
        _ = liveViewStore.openSession(
            sessionID: sid,
            targetKind: surface == .browser ? .browserTab : .desktopApp,
            targetID: activeTabId ?? threadId,
            accessMode: mode
        )
        liveViewStore.setSessionStatus(sessionID: sid, status: .streaming)
        let generation = frameGeneration
        let epoch = targetEpoch
        let frames = service.fullViewFrames(surface: surface, threadId: threadId, tabId: activeTabId)
        frameTask = Task { [weak self] in
            for await event in frames {
                guard let self, !Task.isCancelled else { return }
                await self.apply(event, generation: generation)
            }
        }
        let controls = service.controlUpdates(surface: surface, threadId: threadId, tabId: activeTabId)
        controlTask = Task { [weak self] in
            for await state in controls {
                guard let self, !Task.isCancelled else { return }
                self.applyControl(state, epoch: epoch)
            }
        }
    }

    private func startTabUpdates() {
        tabsTask?.cancel()
        let updates = service.tabUpdates(threadId: threadId)
        tabsTask = Task { [weak self] in
            for await next in updates {
                guard let self, !Task.isCancelled else { return }
                self.applyTabs(next)
            }
        }
    }

    private func applyTabs(_ next: [RemoteBrowserTab]) {
        tabs = listed(next)
        let resolved = RemoteBrowserTabs.resolveActive(tabs, selected: activeTabId)
        if resolved != activeTabId { changeActiveTab(to: resolved) }
    }

    private func listed(_ next: [RemoteBrowserTab]) -> [RemoteBrowserTab] {
        RemoteBrowserTabs.sorted(RemoteBrowserTabs.shown(includingOpenedTab(next), keeping: activeTabId))
    }

    private func apply(_ event: RemoteBrowserFrameEvent, generation: Int) async {
        guard generation == frameGeneration else { return }
        switch event {
        case let .frame(next):
            if let lastFrameSeq, next.seq <= lastFrameSeq {
                droppedStaleFrameCount += 1
                return
            }
            lastFrameSeq = next.seq
            let bytes = next.data
            let decoded = await Task.detached(priority: .userInitiated) {
                Self.decode(bytes)
            }.value
            guard !Task.isCancelled, generation == frameGeneration else { return }
            frame = next
            frameImage = decoded
            streamUnavailableReason = nil
            if let sid = rustSessionID {
                _ = liveViewStore.ingestFrameTelemetry(
                    sessionID: sid,
                    seq: UInt64(max(0, next.seq)),
                    frameWidth: UInt32(clamping: next.width),
                    frameHeight: UInt32(clamping: next.height),
                    viewportWidth: UInt32(clamping: next.viewportWidth ?? next.width),
                    viewportHeight: UInt32(clamping: next.viewportHeight ?? next.height),
                    capturedAtMs: UInt64(max(0, next.capturedAtMs ?? 0)),
                    ageMs: 0
                )
            }
        case let .unavailable(reason):
            frame = nil
            frameImage = nil
            streamUnavailableReason = RemoteBrowserUnavailableReason(wireReason: reason)
            if streamUnavailableReason == .tabClosed, activeTabId == openedTabId { openedTabId = nil }
            if let sid = rustSessionID {
                liveViewStore.setPrivacyCurtain(sessionID: sid, engagedReason: .unknown)
            }
            interactionEpoch += 1
            log("picture unavailable: \(reason)")
        }
    }

    private func applyControl(_ state: RemoteBrowserControlState?, epoch: Int) {
        guard epoch == targetEpoch else { return }
        guard let state else {
            // Session closed: the host dropped every lease on this connection.
            pendingReleases.removeAll()
            activeLease = nil
            control = nil
            return
        }
        if state.controller == .you {
            activeLease = (epoch, state.tabId ?? activeTabId)
            if let sid = rustSessionID {
                liveViewStore.applyControlLease(sessionID: sid, holder: .remoteViewer, leaseID: state.tabId, grantedAtMs: 0, expiresAtMs: 0)
            }
        } else {
            pendingReleases[Self.releaseKey(state.tabId ?? activeTabId)] = nil
            if activeLease?.epoch == epoch { activeLease = nil }
            if let sid = rustSessionID {
                let holder: RustLiveViewLeaseHolder = state.controller == .agent ? .agent : (state.controller == .anotherViewer ? .localOperator : .none)
                liveViewStore.applyControlLease(sessionID: sid, holder: holder, leaseID: nil, grantedAtMs: 0, expiresAtMs: 0)
            }
            if control?.controller == .you { interactionEpoch += 1 }
        }
        control = state
    }

    private func cancelStreams() {
        frameTask?.cancel()
        controlTask?.cancel()
        tabsTask?.cancel()
        activityTask?.cancel()
        frameTask = nil
        controlTask = nil
        tabsTask = nil
        activityTask = nil
        agentActivity.stepRunning = false
        targetEpoch += 1
        controlEpoch += 1
        frameGeneration += 1
        interactionEpoch += 1
        controlInFlight = false
        isControlBusy = false
        frame = nil
        frameImage = nil
        control = nil
        streamUnavailableReason = nil
    }

    func log(_ entry: String) {
        diagnostics.append(RemoteBrowserRedactor.redact(entry))
        if diagnostics.count > Self.diagnosticsLimit {
            diagnostics.removeFirst(diagnostics.count - Self.diagnosticsLimit)
        }
    }

    static func releaseKey(_ tabId: String?) -> String { tabId ?? "" }

    static func isSessionClosed(_ error: any Error) -> Bool {
        (error as? RemoteBrowserServiceError)?.isSessionClosed ?? false
    }

    static func message(for error: any Error, fallback: String) -> String {
        if let serviceError = error as? RemoteBrowserServiceError {
            let message = serviceError.message.trimmingCharacters(in: .whitespacesAndNewlines)
            return message.isEmpty ? fallback : message
        }
        return fallback
    }

    nonisolated static func decode(_ data: Data) -> CGImage? {
        guard !data.isEmpty,
              let source = CGImageSourceCreateWithData(
                  data as CFData,
                  [kCGImageSourceShouldCache: false] as CFDictionary
              ) else { return nil }
        return CGImageSourceCreateImageAtIndex(
            source,
            0,
            [kCGImageSourceShouldCacheImmediately: true] as CFDictionary
        )
    }
}
