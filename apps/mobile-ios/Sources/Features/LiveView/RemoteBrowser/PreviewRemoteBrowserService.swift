import CoreGraphics
import Foundation
import ImageIO

public struct RemoteBrowserRecordedInput: Equatable, Sendable {
    public let tabId: String?
    public let event: RemoteBrowserInputEvent
}

public struct RemoteBrowserRecordedNavigation: Equatable, Sendable {
    public let tabId: String?
    public let url: String
    public var openedNewTab = false
}

/// Deterministic in-memory host for previews, snapshots and tests: three tabs (two agent, one person),
/// generated JPEG frames, recorded input and pause/failure hooks for ordering tests.
private final class PreviewSessionEvents: @unchecked Sendable {
    private let lock = NSLock()
    private var subscribers: [UUID: AsyncStream<RemoteBrowserSessionState>.Continuation] = [:]
    private var latest: RemoteBrowserSessionState?

    /// A new subscriber hears the current state at once, as from the live broker (LivePreviewRelayBroker.subscribeSessionStates).
    func stream() -> AsyncStream<RemoteBrowserSessionState> {
        AsyncStream { continuation in
            let id = UUID()
            lock.lock()
            subscribers[id] = continuation
            let latest = latest
            lock.unlock()
            if let latest { continuation.yield(latest) }
            continuation.onTermination = { [weak self] _ in self?.remove(id) }
        }
    }

    func send(_ state: RemoteBrowserSessionState) {
        lock.lock()
        latest = state
        let current = Array(subscribers.values)
        lock.unlock()
        current.forEach { $0.yield(state) }
    }

    private func remove(_ id: UUID) {
        lock.lock()
        subscribers[id] = nil
        lock.unlock()
    }
}

private final class PreviewSurfaceCalls: @unchecked Sendable {
    private let lock = NSLock()
    private var entries: [String: [RemoteBrowserSurface]] = [:]
    func record(_ method: String, _ surface: RemoteBrowserSurface) {
        lock.lock(); defer { lock.unlock() }
        entries[method, default: []].append(surface)
    }
    func snapshot() -> [String: [RemoteBrowserSurface]] {
        lock.lock(); defer { lock.unlock() }
        return entries
    }
}

public actor PreviewRemoteBrowserService: RemoteBrowserServiceProtocol {
    private nonisolated let sessionEvents = PreviewSessionEvents()
    private nonisolated let surfaceCalls = PreviewSurfaceCalls()
    public nonisolated func recordedSurfaces() -> [String: [RemoteBrowserSurface]] { surfaceCalls.snapshot() }
    private var testSubscribers: [UUID: AsyncStream<Void>.Continuation] = [:]
    private var sessionGeneration: UInt64 = 0
    private var capabilityCalls = 0
    public static let defaultTabs: [RemoteBrowserTab] = [
        RemoteBrowserTab(id: "tab-person-1", owner: .person),
        RemoteBrowserTab(id: "tab-agent-2", owner: .agent),
        RemoteBrowserTab(id: "tab-agent-1", owner: .agent),
    ]
    public static let viewportWidth = 1280
    public static let viewportHeight = 800

    private var tabs: [RemoteBrowserTab]
    private let capabilitySet: RemoteBrowserCapabilities
    private let liveAccessSetting: RemoteBrowserLiveAccess
    private var isOffline = false
    private var seqByTab: [String: Int] = [:]
    private var controllerByTab: [String: RemoteBrowserController] = [:]
    private var frameSubscribers: [UUID: (tabId: String?, continuation: AsyncStream<RemoteBrowserFrameEvent>.Continuation)] = [:]
    private var controlSubscribers: [UUID: (tabId: String?, continuation: AsyncStream<RemoteBrowserControlState?>.Continuation)] = [:]
    private var tabSubscribers: [UUID: AsyncStream<[RemoteBrowserTab]>.Continuation] = [:]
    private var activity = RemoteBrowserAgentActivity(stepRunning: true, emergencyStopped: false)
    private var activitySubscribers: [UUID: AsyncStream<RemoteBrowserAgentActivity>.Continuation] = [:]
    private var inputs: [RemoteBrowserRecordedInput] = []
    private var pausesInput = false
    private var pausedInputContinuations: [CheckedContinuation<Void, Never>] = []
    private var navigationLog: [RemoteBrowserRecordedNavigation] = []
    private var pausesNavigation = false
    private var navigationOpensNewTab = false
    private var pausedNavigationContinuations: [CheckedContinuation<Void, Never>] = []
    private var openedTabId: String?
    private var stopLog: [String] = []
    private var failsStop = false
    private var resumeCalls = 0
    private var failsResume = false
    private var closedTabs: [String] = []
    private var failsCloseTab = false
    private var releaseFailuresRemaining = 0
    private var releases = 0
    private var nextTabNumber = 3
    private var imageCache: [Int: Data] = [:]

    public init(
        tabs: [RemoteBrowserTab] = PreviewRemoteBrowserService.defaultTabs,
        capabilities: RemoteBrowserCapabilities = .all,
        liveAccess: RemoteBrowserLiveAccess = .watchAndControl
    ) {
        self.tabs = tabs
        self.capabilitySet = capabilities
        self.liveAccessSetting = liveAccess
        for tab in tabs {
            controllerByTab[tab.id] = tab.owner == .agent ? .agent : RemoteBrowserController.none
        }
    }

    // MARK: Test hooks

    /// Signals fixture mutations; tests check the corresponding state after each event.
    public func testEvents() -> AsyncStream<Void> {
        let id = UUID()
        return AsyncStream { continuation in
            testSubscribers[id] = continuation
            continuation.onTermination = { _ in Task { await self.removeTestSubscriber(id) } }
        }
    }

    private func removeTestSubscriber(_ id: UUID) { testSubscribers[id] = nil }
    private func signalTestEvent() { for continuation in testSubscribers.values { continuation.yield(()) } }

    public func setOffline(_ offline: Bool) {
        guard isOffline != offline else { return }
        isOffline = offline
        if offline {
            sessionEvents.send(.disconnected)
        } else {
            sessionGeneration += 1
            // A new host session starts its frame sequences over.
            seqByTab = [:]
            sessionEvents.send(.connected(generation: sessionGeneration))
        }
    }

    public nonisolated func sessionStates() -> AsyncStream<RemoteBrowserSessionState> {
        sessionEvents.stream()
    }

    public func pushSessionState(_ state: RemoteBrowserSessionState) { sessionEvents.send(state) }
    /// The connection is replaced but the session stream has not announced it yet, so the view model still
    /// believes the old session is live (ordering tests).
    public func replaceConnectionBeforeAnnouncing() {
        sessionGeneration += 1
        seqByTab = [:]
    }
    public func capabilityCallCount() -> Int { capabilityCalls }
    public func recordedInputs() -> [RemoteBrowserRecordedInput] { inputs }
    public func navigations() -> [RemoteBrowserRecordedNavigation] { navigationLog }
    public func stopReasons() -> [String] { stopLog }
    public func resumeCallCount() -> Int { resumeCalls }
    public func closedTabIDs() -> [String] { closedTabs }
    public func releaseCount() -> Int { releases }
    public func lastOpenedTabId() -> String? { openedTabId }
    public func setFailsStop(_ fails: Bool) { failsStop = fails }
    public func setFailsResume(_ fails: Bool) { failsResume = fails }
    public func setFailsCloseTab(_ fails: Bool) { failsCloseTab = fails }
    public func setReleaseFailures(_ count: Int) { releaseFailuresRemaining = count }
    public func setPausesInput(_ pauses: Bool) { pausesInput = pauses }
    public func pausedInputCount() -> Int { pausedInputContinuations.count }
    public func pausedNavigationCount() -> Int { pausedNavigationContinuations.count }

    public func resumeInputs() {
        let waiting = pausedInputContinuations
        pausedInputContinuations = []
        waiting.forEach { $0.resume() }
    }

    public func setPausesNavigation(_ pauses: Bool, openInNewTab: Bool) {
        pausesNavigation = pauses
        navigationOpensNewTab = openInNewTab
    }

    public func resumeNavigations() {
        let waiting = pausedNavigationContinuations
        pausedNavigationContinuations = []
        waiting.forEach { $0.resume() }
    }

    /// Emits a frame with an explicit sequence number to every subscriber of the tab.
    public func pushFrame(tabId: String, seq: Int) {
        seqByTab[tabId] = max(seqByTab[tabId] ?? 0, seq)
        let event = RemoteBrowserFrameEvent.frame(makeFrame(tabId: tabId, seq: seq))
        for subscriber in frameSubscribers.values where resolve(subscriber.tabId) == tabId {
            subscriber.continuation.yield(event)
        }
    }

    public func pushUnavailable(tabId: String, reason: String) {
        for subscriber in frameSubscribers.values where resolve(subscriber.tabId) == tabId {
            subscriber.continuation.yield(.unavailable(reason: reason))
        }
    }

    /// The agent (or another viewer) takes the tab, as the host's control stream would report.
    public func setController(tabId: String, controller: RemoteBrowserController) {
        controllerByTab[tabId] = controller
        broadcastControl(tabId: tabId)
    }

    /// The host reports tabs it had not listed yet.
    public func hostListsTabs(_ listed: [RemoteBrowserTab]) {
        tabs = listed
        for continuation in tabSubscribers.values { continuation.yield(tabs) }
    }

    /// The host closed a tab: the owners stream drops it and its frame stream reports windowGone.
    public func hostClosedTab(_ tabId: String) {
        tabs.removeAll { $0.id == tabId }
        controllerByTab[tabId] = nil
        for continuation in tabSubscribers.values { continuation.yield(tabs) }
        pushUnavailable(tabId: tabId, reason: "windowGone")
    }

    // MARK: Contract

    /// The agent starts or ends a step, or the computer stops or resumes agent control.
    public func setAgentActivity(_ next: RemoteBrowserAgentActivity) {
        activity = next
        for continuation in activitySubscribers.values { continuation.yield(next) }
    }

    public nonisolated func agentActivity(threadId: String) -> AsyncStream<RemoteBrowserAgentActivity> {
        AsyncStream { continuation in
            let id = UUID()
            continuation.onTermination = { _ in Task { await self.removeActivitySubscriber(id) } }
            Task { await self.addActivitySubscriber(id, continuation) }
        }
    }

    private func addActivitySubscriber(_ id: UUID, _ continuation: AsyncStream<RemoteBrowserAgentActivity>.Continuation) {
        activitySubscribers[id] = continuation
        continuation.yield(activity)
    }

    private func removeActivitySubscriber(_ id: UUID) { activitySubscribers[id] = nil }

    public func capabilities() async throws -> RemoteBrowserCapabilities {
        capabilityCalls += 1
        try requireOnline()
        return capabilitySet
    }

    public func liveAccess(surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess {
        surfaceCalls.record("liveAccess", surface)
        try requireOnline()
        return liveAccessSetting
    }

    public func frameSubscriberCount() -> Int { frameSubscribers.count }

    public func listTabs(threadId: String) async throws -> [RemoteBrowserTab] {
        try requireOnline()
        return tabs
    }

    public nonisolated func tabUpdates(threadId: String) -> AsyncStream<[RemoteBrowserTab]> {
        AsyncStream { continuation in
            let id = UUID()
            continuation.onTermination = { _ in Task { await self.removeTabSubscriber(id) } }
            Task { await self.addTabSubscriber(id, continuation) }
        }
    }

    public nonisolated func frames(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent> {
        surfaceCalls.record("frames", surface)
        return AsyncStream { continuation in
            let id = UUID()
            continuation.onTermination = { _ in Task { await self.removeFrameSubscriber(id) } }
            Task { await self.addFrameSubscriber(id, tabId: tabId, continuation) }
        }
    }

    public nonisolated func controlUpdates(
        surface: RemoteBrowserSurface,
        threadId: String,
        tabId: String?
    ) -> AsyncStream<RemoteBrowserControlState?> {
        surfaceCalls.record("controlUpdates", surface)
        return AsyncStream { continuation in
            let id = UUID()
            continuation.onTermination = { _ in Task { await self.removeControlSubscriber(id) } }
            Task { await self.addControlSubscriber(id, tabId: tabId, continuation) }
        }
    }

    public func takeControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? {
        surfaceCalls.record("takeControl", surface)
        try requireOnline()
        guard capabilitySet.liveControl else {
            throw RemoteBrowserServiceError.refused(
                reason: "not_available",
                message: "Live control is not enabled on this host."
            )
        }
        guard let tab = resolve(tabId) else {
            throw RemoteBrowserServiceError.refused(reason: "windowGone", message: "This tab was closed.")
        }
        if controllerByTab[tab] != .anotherViewer {
            controllerByTab[tab] = .you
        }
        broadcastControl(tabId: tab)
        return controlState(tabId: tab)
    }

    public func releaseControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? {
        surfaceCalls.record("releaseControl", surface)
        try requireOnline()
        releases += 1
        signalTestEvent()
        if releaseFailuresRemaining > 0 {
            releaseFailuresRemaining -= 1
            throw RemoteBrowserServiceError.failed("Could not release control.")
        }
        guard let tab = resolve(tabId) else { return nil }
        if controllerByTab[tab] == .you {
            controllerByTab[tab] = RemoteBrowserController.none
            broadcastControl(tabId: tab)
        }
        return controlState(tabId: tab)
    }

    @discardableResult
    public func sendInput(
        surface: RemoteBrowserSurface, threadId: String, tabId: String?, event: RemoteBrowserInputEvent, session: UInt64?
    ) async throws -> UInt64 {
        surfaceCalls.record("sendInput", surface)
        try requireOnline()
        if let session, session != sessionGeneration { throw RemoteBrowserServiceError.disconnected }
        // The event is written to the current connection now; a pause only delays the acknowledgement.
        let sentOn = sessionGeneration
        if pausesInput {
            await withCheckedContinuation { pausedInputContinuations.append($0); signalTestEvent() }
        }
        inputs.append(RemoteBrowserRecordedInput(tabId: tabId, event: event))
        signalTestEvent()
        return sentOn
    }

    public func navigate(threadId: String, tabId: String?, url: String) async throws -> RemoteBrowserControlState? {
        try requireOnline()
        navigationLog.append(RemoteBrowserRecordedNavigation(tabId: tabId, url: url))
        if pausesNavigation {
            await withCheckedContinuation { pausedNavigationContinuations.append($0); signalTestEvent() }
        }
        if navigationOpensNewTab { return addTab(controller: .agent) }
        guard let tab = resolve(tabId) else { return nil }
        controllerByTab[tab] = .you
        return controlState(tabId: tab)
    }

    public func openTab(threadId: String, url: String) async throws -> RemoteBrowserControlState? {
        try requireOnline()
        navigationLog.append(RemoteBrowserRecordedNavigation(tabId: nil, url: url, openedNewTab: true))
        if pausesNavigation {
            await withCheckedContinuation { pausedNavigationContinuations.append($0); signalTestEvent() }
        }
        // The host opens the tab without giving anyone its lease (live_control/navigate.rs).
        return addTab(controller: .none)
    }

    private func addTab(controller: RemoteBrowserController) -> RemoteBrowserControlState {
        nextTabNumber += 1
        let newTab = RemoteBrowserTab(id: "tab-agent-\(nextTabNumber)", owner: .agent)
        tabs.append(newTab)
        controllerByTab[newTab.id] = controller
        openedTabId = newTab.id
        for continuation in tabSubscribers.values { continuation.yield(tabs) }
        return controlState(tabId: newTab.id)
    }

    public func stopBrowserControl(surface: RemoteBrowserSurface, reason: String) async throws {
        surfaceCalls.record("stop", surface)
        try requireOnline()
        if failsStop { throw RemoteBrowserServiceError.failed("") }
        stopLog.append(reason)
    }

    public func resumeBrowserControl(surface: RemoteBrowserSurface, threadId: String) async throws {
        _ = threadId
        surfaceCalls.record("resume", surface)
        try requireOnline()
        if failsResume {
            throw RemoteBrowserServiceError.failed("Could not resume computer use.")
        }
        resumeCalls += 1
        signalTestEvent()
    }

    public func closeTab(threadId: String, tabId: String) async throws {
        _ = threadId
        surfaceCalls.record("closeTab", .browser)
        try requireOnline()
        if failsCloseTab {
            throw RemoteBrowserServiceError.failed("Could not close browser tab.")
        }
        closedTabs.append(tabId)
        hostClosedTab(tabId)
        signalTestEvent()
    }

    // MARK: Internals

    private func requireOnline() throws {
        if isOffline { throw RemoteBrowserServiceError.disconnected }
    }

    private func resolve(_ tabId: String?) -> String? {
        if let tabId { return tabs.contains { $0.id == tabId } ? tabId : nil }
        return RemoteBrowserTabs.sorted(tabs).first?.id
    }

    private func controlState(tabId: String) -> RemoteBrowserControlState {
        let controller = controllerByTab[tabId] ?? RemoteBrowserController.none
        return RemoteBrowserControlState(
            tabId: tabId,
            controller: controller,
            canOperate: controller == .you,
            generation: releases,
            viewportWidth: Self.viewportWidth,
            viewportHeight: Self.viewportHeight
        )
    }

    private func broadcastControl(tabId: String) {
        let state = controlState(tabId: tabId)
        for subscriber in controlSubscribers.values where resolve(subscriber.tabId) == tabId {
            subscriber.continuation.yield(state)
        }
    }

    private func addTabSubscriber(_ id: UUID, _ continuation: AsyncStream<[RemoteBrowserTab]>.Continuation) {
        tabSubscribers[id] = continuation
    }

    private func removeTabSubscriber(_ id: UUID) { tabSubscribers[id] = nil }

    private func addFrameSubscriber(
        _ id: UUID,
        tabId: String?,
        _ continuation: AsyncStream<RemoteBrowserFrameEvent>.Continuation
    ) {
        frameSubscribers[id] = (tabId, continuation)
        signalTestEvent()
        if isOffline {
            continuation.yield(.unavailable(reason: "disconnected"))
            return
        }
        guard let tab = resolve(tabId) else {
            continuation.yield(.unavailable(reason: "windowGone"))
            return
        }
        let seq = (seqByTab[tab] ?? 0) + 1
        seqByTab[tab] = seq
        continuation.yield(.frame(makeFrame(tabId: tab, seq: seq)))
    }

    private func removeFrameSubscriber(_ id: UUID) { frameSubscribers[id] = nil; signalTestEvent() }

    private func addControlSubscriber(
        _ id: UUID,
        tabId: String?,
        _ continuation: AsyncStream<RemoteBrowserControlState?>.Continuation
    ) {
        controlSubscribers[id] = (tabId, continuation)
        if isOffline {
            continuation.yield(nil)
        } else if let tab = resolve(tabId) {
            continuation.yield(controlState(tabId: tab))
        }
    }

    private func removeControlSubscriber(_ id: UUID) { controlSubscribers[id] = nil }

    private func makeFrame(tabId: String, seq: Int) -> RemoteBrowserFrame {
        let variant = abs(tabId.unicodeScalars.reduce(0) { $0 &+ Int($1.value) }) % 3
        let data: Data
        if let cached = imageCache[variant] {
            data = cached
        } else {
            data = RemoteBrowserFixtureRenderer.jpeg(width: 960, height: 600, variant: variant) ?? Data()
            imageCache[variant] = data
        }
        return RemoteBrowserFrame(
            tabId: tabId,
            seq: seq,
            width: 960,
            height: 600,
            viewportWidth: Self.viewportWidth,
            viewportHeight: Self.viewportHeight,
            data: data,
            capturedAtMs: Int64(seq) * 200,
            cursor: controllerByTab[tabId] == .agent ? RemoteBrowserNormalizedPoint(x: 0.62, y: 0.44) : nil,
            cursorPhase: controllerByTab[tabId] == .agent ? "moving" : "hidden"
        )
    }
}

/// Draws a neutral page mock (navigation bar, hero, text lines, cards) and encodes it as a JPEG.
enum RemoteBrowserFixtureRenderer {
    static func jpeg(width: Int, height: Int, variant: Int) -> Data? {
        guard let context = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
        ) else {
            return nil
        }
        let w = CGFloat(width)
        let h = CGFloat(height)
        // CoreGraphics draws from the bottom; flip so the layout reads top-down.
        context.translateBy(x: 0, y: h)
        context.scaleBy(x: 1, y: -1)

        func fill(_ gray: CGFloat, _ rect: CGRect, radius: CGFloat = 0) {
            context.setFillColor(CGColor(red: gray, green: gray, blue: gray + 0.01, alpha: 1))
            context.addPath(CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil))
            context.fillPath()
        }

        fill(0.985, CGRect(x: 0, y: 0, width: w, height: h))
        fill(0.93, CGRect(x: 0, y: 0, width: w, height: 64))
        fill(0.16, CGRect(x: 32, y: 22, width: 92, height: 20), radius: 6)
        for index in 0..<4 {
            fill(0.62, CGRect(x: w - 420 + CGFloat(index) * 96, y: 26, width: 64, height: 12), radius: 6)
        }
        let heroTop: CGFloat = 112 + CGFloat(variant) * 12
        fill(0.2, CGRect(x: 64, y: heroTop, width: w * (0.52 - CGFloat(variant) * 0.06), height: 34), radius: 8)
        fill(0.2, CGRect(x: 64, y: heroTop + 48, width: w * 0.36, height: 34), radius: 8)
        for line in 0..<3 {
            fill(0.7, CGRect(x: 64, y: heroTop + 112 + CGFloat(line) * 26, width: w * (0.58 - CGFloat(line) * 0.08), height: 12), radius: 6)
        }
        fill(0.12, CGRect(x: 64, y: heroTop + 206, width: 148, height: 44), radius: 22)
        let cardTop = heroTop + 290
        let cardWidth = (w - 128 - 48) / 3
        for card in 0..<3 {
            let x = 64 + CGFloat(card) * (cardWidth + 24)
            fill(0.94, CGRect(x: x, y: cardTop, width: cardWidth, height: h - cardTop - 32), radius: 14)
            fill(0.55, CGRect(x: x + 20, y: cardTop + 24, width: cardWidth * 0.6, height: 14), radius: 7)
            fill(0.78, CGRect(x: x + 20, y: cardTop + 52, width: cardWidth * 0.8, height: 10), radius: 5)
        }

        guard let image = context.makeImage() else { return nil }
        let output = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(output as CFMutableData, "public.jpeg" as CFString, 1, nil) else {
            return nil
        }
        CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: 0.82] as CFDictionary)
        guard CGImageDestinationFinalize(destination) else { return nil }
        return output as Data
    }
}
