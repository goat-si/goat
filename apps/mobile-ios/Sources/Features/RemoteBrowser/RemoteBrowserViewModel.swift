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
    public internal(set) var isControlBusy = false
    public internal(set) var isStopping = false
    public internal(set) var isNavigating = false
    public internal(set) var isForeground = true
    public internal(set) var browserStoppedNotice: String?
    public internal(set) var errorMessage: String?
    public internal(set) var addressError: String?
    public var addressDraft = "" {
        didSet {
            if addressDraft != oldValue, addressError != nil { addressError = nil }
        }
    }

    public var textDraft = ""
    public internal(set) var diagnostics: [String] = []
    public internal(set) var blockedActionCount = 0
    public internal(set) var droppedStaleFrameCount = 0
    public internal(set) var lastDispatchedActionSeq = 0
    /// Bumps whenever the target, stop, curtain or lease changes so the viewport forgets a touch in progress.
    public internal(set) var interactionEpoch = 0

    var tabsLoaded = false
    var streamUnavailableReason: RemoteBrowserUnavailableReason?
    var inputLatchedOff = false
    var pendingReleases: [String: String] = [:]

    @ObservationIgnored let service: any RemoteBrowserServiceProtocol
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
    @ObservationIgnored var reconcileTask: Task<Void, Never>?
    @ObservationIgnored var inputTail: Task<Void, Never>?
    @ObservationIgnored var controlTail: Task<Void, Never>?
    @ObservationIgnored var loadRetryTask: Task<Void, Never>?

    public init(
        service: any RemoteBrowserServiceProtocol,
        threadId: String,
        initialTabId: String? = nil,
        remoteMachineName: String? = nil,
        sleep: @escaping @Sendable (UInt64) async -> Void = { milliseconds in
            try? await Task.sleep(nanoseconds: milliseconds * 1_000_000)
        }
    ) {
        self.service = service
        self.threadId = threadId
        self.activeTabId = initialTabId
        self.remoteMachineName = remoteMachineName
        self.sleep = sleep
    }

    // MARK: Derived state

    /// Why no picture is shown, or nil while it is live.
    public var unavailableReason: RemoteBrowserUnavailableReason? {
        guard loadState == .live else { return nil }
        if liveAccess == .off { return .liveAccessOff }
        if !capabilities.previewFrames { return .hostUnsupported }
        if let streamUnavailableReason { return streamUnavailableReason }
        if tabsLoaded, tabs.isEmpty, frame == nil { return .tabClosed }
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
            && liveAccess == .watchAndControl
            && !isControlBusy
            && !isStopping
            && control?.controller != .anotherViewer
            && !(unavailableReason?.blocksControl ?? false)
    }

    /// RN: Take control is hidden (not dimmed) in view-only live access unless this phone already holds control.
    public var showsTakeControl: Bool { isInControl || liveAccess != .viewOnly }

    /// The address field is offered to a phone that may take control; it works only while in control.
    public var showsAddressBar: Bool {
        loadState == .live && capabilities.liveControl && liveAccess == .watchAndControl
    }

    /// The Tabs menu appears with two or more tabs.
    public var showsTabMenu: Bool { tabs.count > 1 }

    public var showsStop: Bool {
        loadState == .live && capabilities.computerUseStop && unavailableReason != .disconnected
            && browserStoppedNotice == nil
    }

    public var stopDisclosure: String? {
        guard showsStop else { return nil }
        let machine = remoteMachineName ?? "this machine"
        return "Stop pauses all agent control of browsers, screens and devices on \(machine) right away. The conversation keeps going. Resume on desktop."
    }

    public var statusNotice: String? {
        if control?.controller == .anotherViewer { return "Another viewer is in control." }
        if loadState == .live, !capabilities.liveControl, unavailableReason == nil {
            return "Live control is not enabled on this host."
        }
        if loadState == .live, liveAccess == .viewOnly { return RemoteBrowserUnavailableReason.liveAccessViewOnly.message }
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

    public func tabLabel(at index: Int) -> String { "Browser \(index + 1)" }

    // MARK: Lifecycle

    public func load() async {
        cancelStreams()
        loadState = .loading
        errorMessage = nil
        do {
            capabilities = try await service.capabilities()
            liveAccess = try await service.liveAccess()
            let initial = try await service.listTabs(threadId: threadId)
            tabs = RemoteBrowserTabs.sorted(initial)
            tabsLoaded = true
            activeTabId = RemoteBrowserTabs.resolveActive(tabs, selected: activeTabId)
            loadState = .live
            startTabUpdates()
            retarget()
        } catch {
            loadState = .failed(Self.message(for: error, fallback: RemoteBrowserUnavailableReason.loadFailed.message))
            log("load failed: \(Self.message(for: error, fallback: "unknown"))")
            scheduleLoadRetry()
        }
    }

    /// RN has no reconnect control: its streams resubscribe on their own when the session returns. A failed
    /// load therefore retries by itself (250 ms doubling to 5 s) while the screen is open and in the foreground.
    func scheduleLoadRetry() {
        guard loadRetryTask == nil else { return }
        loadRetryTask = Task { [weak self] in
            var attempt = 0
            while let self, case .failed = self.loadState, self.isForeground, !Task.isCancelled {
                let delay = min(250 * (1 << UInt64(min(attempt, 5))), 5_000)
                await self.sleep(UInt64(delay))
                attempt = min(attempt + 1, 5)
                guard case .failed = self.loadState, self.isForeground, !Task.isCancelled else { break }
                if !self.pendingReleases.isEmpty { self.scheduleReconcile() }
                self.loadRetryTask = nil
                await self.load()
                return
            }
            self?.loadRetryTask = nil
        }
    }

    /// Leaving the screen: release the lease, stop every stream and drop queued work.
    public func teardown() {
        releaseLeaseForTargetChange()
        cancelStreams()
        inputTail = nil
        controlTail = nil
        loadRetryTask?.cancel()
        loadRetryTask = nil
        loadState = .idle
    }

    /// RN useAppForeground: only the background state drops the picture and gives the lease back; inactive
    /// (Control Center, the app switcher, system prompts) keeps the live view.
    public func setForeground(_ foreground: Bool) {
        guard foreground != isForeground else { return }
        isForeground = foreground
        if foreground, case .failed = loadState { scheduleLoadRetry() }
        retarget()
    }

    public func selectTab(_ tabId: String) {
        guard tabId != activeTabId else { return }
        changeActiveTab(to: tabId)
    }

    // MARK: Streams

    func changeActiveTab(to tabId: String?) {
        activeTabId = tabId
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
        let generation = frameGeneration
        let epoch = targetEpoch
        let frames = service.frames(threadId: threadId, tabId: activeTabId)
        frameTask = Task { [weak self] in
            for await event in frames {
                guard let self, !Task.isCancelled else { return }
                self.apply(event, generation: generation)
            }
        }
        let controls = service.controlUpdates(threadId: threadId, tabId: activeTabId)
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
        tabs = RemoteBrowserTabs.sorted(next)
        let resolved = RemoteBrowserTabs.resolveActive(tabs, selected: activeTabId)
        if resolved != activeTabId { changeActiveTab(to: resolved) }
    }

    private func apply(_ event: RemoteBrowserFrameEvent, generation: Int) {
        guard generation == frameGeneration else { return }
        switch event {
        case let .frame(next):
            if let lastFrameSeq, next.seq <= lastFrameSeq {
                droppedStaleFrameCount += 1
                return
            }
            lastFrameSeq = next.seq
            frame = next
            frameImage = Self.decode(next.data)
            streamUnavailableReason = nil
        case let .unavailable(reason):
            frame = nil
            frameImage = nil
            streamUnavailableReason = RemoteBrowserUnavailableReason(wireReason: reason)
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
        } else {
            pendingReleases[Self.releaseKey(state.tabId ?? activeTabId)] = nil
            if activeLease?.epoch == epoch { activeLease = nil }
            if control?.controller == .you { interactionEpoch += 1 }
        }
        control = state
    }

    private func cancelStreams() {
        frameTask?.cancel()
        controlTask?.cancel()
        tabsTask?.cancel()
        frameTask = nil
        controlTask = nil
        tabsTask = nil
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

    static func decode(_ data: Data) -> CGImage? {
        guard !data.isEmpty, let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        return CGImageSourceCreateImageAtIndex(source, 0, nil)
    }
}
