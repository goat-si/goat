import SwiftUI

/// The thread's entry points behind the floating working control (RN `ThreadDetailScreen.tsx:1632-1665`). Each one
/// exists only while its route can open, so a segment never shows a dead button.
public struct ThreadFloatingControlDestinations {
    /// Each entry takes the machine the thread resolved to; the route that opened the thread may name none
    /// (P12I-06, P14C-02).
    public var openDevicePreview: ((_ environmentID: String) -> Void)?
    public var openBrowserPreview: ((_ environmentID: String) -> Void)?
    /// Takes the machine the thread resolved to; the route that opened the thread may name none.
    public var openAgents: ((_ environmentID: String) -> Void)?
    /// Background work's sheet: the background status and its composer card open it (RN `openBackgroundWork`).
    public var openBackgroundWork: ((_ environmentID: String) -> Void)?

    public init(
        openDevicePreview: ((_ environmentID: String) -> Void)? = nil,
        openBrowserPreview: ((_ environmentID: String) -> Void)? = nil,
        openAgents: ((_ environmentID: String) -> Void)? = nil,
        openBackgroundWork: ((_ environmentID: String) -> Void)? = nil
    ) {
        self.openDevicePreview = openDevicePreview
        self.openBrowserPreview = openBrowserPreview
        self.openAgents = openAgents
        self.openBackgroundWork = openBackgroundWork
    }
}

/// What the thread knows for the floating control at one moment.
public struct ThreadFloatingControlInput: Equatable, Sendable {
    public var isDraft = false
    /// RN `contentPresentationKind === "ready"`: the thread loaded and its feed has rows.
    public var isReady = false
    /// RN `endFollowEnabled`.
    public var followsEnd = true
    public var devicePreviewCount = 0
    public var browserTabCount = 0
    public var agents: AgentPillSegment?
    public var canOpenDevicePreview = false
    public var canOpenBrowserPreview = false
    public var canOpenAgents = false

    public init() {}
}

extension ThreadFloatingControlInput {
    /// The live counts and which of their screens can open.
    @MainActor
    init(floating: ThreadFloatingControlModel, entries: ThreadFloatingControlDestinations, isDraft: Bool) {
        self.init()
        self.isDraft = isDraft
        devicePreviewCount = floating.devicePreviewCount
        browserTabCount = floating.browserTabCount
        canOpenDevicePreview = entries.openDevicePreview != nil
        canOpenBrowserPreview = entries.openBrowserPreview != nil
    }
}

public enum ThreadFloatingControlLogic {
    /// RN `floating-working-control.tsx:214-291` with the thread's gates (`ThreadDetailScreen.tsx:812-813`,
    /// `:1640-1665`): each segment shows only when its count is above zero and its screen can open. Stop comes only
    /// from a stop or background status (`floating-working-control.tsx:96-99`), which this lane does not render yet.
    public static func state(_ input: ThreadFloatingControlInput) -> FloatingControlState {
        FloatingControlState(
            devicePreviewCount: input.canOpenDevicePreview ? input.devicePreviewCount : 0,
            // RN `serverBrowserEnabled` and `goat2Enabled` are both off for a draft (`ThreadDetailScreen.tsx:347-353`).
            browserTabCount: input.canOpenBrowserPreview && !input.isDraft ? input.browserTabCount : 0,
            agents: input.canOpenAgents ? input.agents : nil,
            stop: nil,
            showsScrollToEnd: !input.isDraft && input.isReady && !input.followsEnd
        )
    }

    /// What Thread Detail's band draws: only scroll-to-end. The tabs and devices are on the status line with computer use, the
    /// goal, the agents and the background work, one pill above the composer (JUN, 2026-12-26).
    public static func bandState(_ input: ThreadFloatingControlInput) -> FloatingControlState {
        FloatingControlState(showsScrollToEnd: state(input).showsScrollToEnd)
    }

    /// RN `useThreadServerBrowserTabCount` (`state/preview.ts:205-226`): only agent-owned tabs count.
    public static func browserTabCount(_ tabs: [RemoteBrowserTab]) -> Int {
        tabs.filter { $0.owner == .agent }.count
    }

    /// RN `threadDevicePreviewCountAtom` (`state/device.ts:16-30`): sessions that belong to the thread; an unread
    /// or failed device state counts none.
    public static func devicePreviewCount(_ snapshot: DeviceServiceSnapshot?, threadId: String) -> Int {
        snapshot?.sessions.filter { $0.threadId == threadId }.count ?? 0
    }

    /// RN `FLOATING_WORKING_CONTROL_COVERAGE`: 44 pt control, 8 pt gaps, 6 pt composer inset
    /// (`floating-working-control.tsx:39-72`). The feed always reserves it above the composer.
    public static let coverage: CGFloat = 44 + 8 - 6 + 8
    /// RN `CONTROL_OVERLAY_OFFSET - CONTROL_HEIGHT`: the capsule sits this far above the composer's top edge.
    public static let bottomGap: CGFloat = 44 + 8 - 6 - 44

    /// RN `showFloatingStatus` (`ThreadDetailScreen.tsx:913-919`): the feed keeps the control's coverage only while the
    /// capsule shows a status or a segment; the scroll-to-end circle alone floats over the feed.
    static func reservesCoverage(_ state: FloatingControlState, hasStatus: Bool) -> Bool {
        hasStatus || state.hasCapsule
    }

    /// Room the pending card leaves above itself for the band (P16N-02): the band's coverage while it reserves one.
    /// RN lifts the control above the card by the card's coverage (`ThreadDetailScreen.tsx:1186-1197`); native keeps
    /// the band at the card's top edge and caps the card so the band stays below the header.
    /// An open find bar at the feed's top edge keeps its own height above the band, so the two never overlap.
    /// The scroll-to-end circle alone gives the feed no coverage, but it still floats over the feed's bottom edge, so
    /// the card keeps its room as well (P18B-06).
    static func pendingTopReserve(_ state: FloatingControlState, hasStatus: Bool, findBarHeight: CGFloat = 0) -> CGFloat {
        pendingTopReserve(state, hasStatus: hasStatus, findBarHeight: findBarHeight, capsuleHeight: controlHeight)
    }

    /// The same with the capsule's measured height.
    static func pendingTopReserve(
        _ state: FloatingControlState, hasStatus: Bool, findBarHeight: CGFloat, capsuleHeight: CGFloat
    ) -> CGFloat {
        let bandShows = reservesCoverage(state, hasStatus: hasStatus) || state.showsScrollToEnd
        return (bandShows ? coverage(capsuleHeight: capsuleHeight) : 0) + max(0, findBarHeight)
    }

    /// RN's control height (`floating-working-control.tsx:39-72`).
    static let controlHeight: CGFloat = 44

    /// The band's coverage for a capsule of `capsuleHeight`: RN's coverage, grown by what a larger Dynamic Type size
    /// adds to the 44 pt control, so the feed's last row and the room above the card are never short (P18B-06).
    static func coverage(capsuleHeight: CGFloat) -> CGFloat {
        coverage + max(0, capsuleHeight - controlHeight)
    }

    /// RN `composerPopoverLift` (`ThreadDetailScreen.tsx:1180-1184`): an open '@' or '/' menu lifts the control by its
    /// height plus 8 pt, so the control never sits over the menu's rows; nothing while the composer slot is hidden.
    static func popoverLift(popoverHeight: CGFloat, composerHidden: Bool) -> CGFloat {
        popoverLift(popoverHeight: popoverHeight, composerHidden: composerHidden, pendingSlotHeight: 0)
    }

    /// The same with the pending card slot between the composer and the band. RN lifts the control by the larger of the
    /// card's coverage and the menu lift (`ThreadDetailScreen.tsx:1186-1197`); the band already sits on the card's top
    /// edge, so it moves only by what the menu reaches above the card (P18B-07).
    static func popoverLift(popoverHeight: CGFloat, composerHidden: Bool, pendingSlotHeight: CGFloat) -> CGFloat {
        guard !composerHidden, popoverHeight > 0 else { return 0 }
        return max(0, popoverHeight + 8 - max(0, pendingSlotHeight))
    }

    /// RN `threadMachineKey` (`fleet/threadMachine.ts:6-21`): a relayed thread's id is `goat2-remote:<node>:<id>`. The native
    /// summary has no `source.remoteMachine` yet, so the id is the only signal.
    static func isRemoteMachineThread(_ threadID: String) -> Bool {
        threadID.range(of: #"^goat2-remote:[^:]+:.+$"#, options: .regularExpression) != nil
    }
}

/// The live counts and agents roster behind the control. Each read fails closed to "nothing to show", as RN's
/// atoms do (`AsyncResult.getOrElse(() => null)`).
@MainActor @Observable
public final class ThreadFloatingControlModel {
    public private(set) var devicePreviewCount = 0
    public private(set) var browserTabCount = 0
    public private(set) var browserTabs: [RemoteBrowserTab] = []
    public private(set) var agents: AgentPillSegment?
    private(set) var roster: ThreadAgentRoster?
    /// This connection may stop the thread's agents by name.
    private(set) var canStopAgents = false
    /// The thread's pending background work (RN `pendingBackgroundTasks` on the thread shell).
    public internal(set) var backgroundWork: ThreadBackgroundWork?
    /// The thread's side chats, for its status line.
    private(set) var sideChats = ThreadSideChats()
    /// RN `statusRequests`, kept per thread above the screen so a remounted screen sees a stop still pending.
    let stopStore: ThreadBackgroundStopStore
    /// RN `Dialog.alert("Could not stop background work", …)` (`ThreadDetailScreen.tsx:747-756`).
    public var backgroundStopFailure: String?

    /// RN's device state is reactive; the device service has no snapshot stream, so the count is read again at
    /// this interval while the thread on screen has a device.
    public static let devicePollInterval: Duration = .seconds(5)
    /// The interval without a device. Another thread and the return to the app read at once.
    public static let idleDevicePollInterval: Duration = .seconds(60)
    @ObservationIgnored private let devicePollInterval: Duration
    @ObservationIgnored private let idleDevicePollInterval: Duration
    @ObservationIgnored private let clock: any Clock<Duration>
    @ObservationIgnored private let foregroundNotification: Notification.Name
    @ObservationIgnored private var devicePause: Task<Void, Never>?
    @ObservationIgnored private var failedDeviceReads = 0
    /// The app came back. A read that was under way then may be from before, so another one follows it.
    @ObservationIgnored private var readsDevicesAgain = false

    public static var defaultForegroundNotification: Notification.Name {
        #if canImport(UIKit)
        SuspensionLifecycleNotifications.uiKitDefault.willEnterForeground
        #else
        SuspensionLifecycleNotifications.platformDefault.willEnterForeground
        #endif
    }

    public init(
        stopStore: ThreadBackgroundStopStore = .shared,
        devicePollInterval: Duration = ThreadFloatingControlModel.devicePollInterval,
        idleDevicePollInterval: Duration = ThreadFloatingControlModel.idleDevicePollInterval,
        clock: any Clock<Duration> = ContinuousClock(),
        foregroundNotification: Notification.Name = ThreadFloatingControlModel.defaultForegroundNotification
    ) {
        self.stopStore = stopStore
        self.devicePollInterval = devicePollInterval
        self.idleDevicePollInterval = idleDevicePollInterval
        self.clock = clock
        self.foregroundNotification = foregroundNotification
    }

    func receiveAgents(_ roster: ThreadAgentRoster?, canStop: Bool? = nil) {
        self.roster = roster
        if let canStop { canStopAgents = canStop }
        agents = roster.flatMap { resolveAgentPillSegment(deriveAgentTurnRoster(runs: $0.runs, agents: $0.agents)) }
    }

    func receiveTabs(_ tabs: [RemoteBrowserTab]) {
        browserTabs = tabs.filter { $0.owner == .agent }
        browserTabCount = ThreadFloatingControlLogic.browserTabCount(tabs)
    }

    func receiveDevices(_ snapshot: DeviceServiceSnapshot?, threadId: String) {
        devicePreviewCount = ThreadFloatingControlLogic.devicePreviewCount(snapshot, threadId: threadId)
    }

    /// Reads every source until the task is cancelled (the thread leaves the screen).
    public func run(environmentID: String, threadID: String, client: any GoatCoreClientProtocol, live: LiveSurfaceClients) async {
        guard !Task.isCancelled else { return }
        let scopedLive = live.scoped(to: environmentID)
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await self.followAgents(environmentID: environmentID, threadID: threadID, client: client) }
            group.addTask { await self.followBackgroundWork(environmentID: environmentID, threadID: threadID, client: client) }
            group.addTask { await self.followSideChats(environmentID: environmentID, threadID: threadID, client: client) }
            if let browser = scopedLive.browser {
                group.addTask { await self.followTabs(threadID: threadID, service: browser) }
            }
            if let device = scopedLive.device {
                group.addTask { await self.pollDevices(threadID: threadID, client: device) }
                group.addTask { await self.readDevicesOnReturn() }
            }
        }
    }

    func receiveSideChats(_ chats: ThreadSideChats) { sideChats = chats }

    /// The last ones stay while the computer is away.
    private func followSideChats(environmentID: String, threadID: String, client: any GoatCoreClientProtocol) async {
        do {
            for try await chats in client.subscribeSideChats(environmentID: environmentID, threadID: threadID) {
                guard !Task.isCancelled else { return }
                receiveSideChats(chats)
            }
        } catch {}
    }

    private func followAgents(environmentID: String, threadID: String, client: any GoatCoreClientProtocol) async {
        do {
            for try await roster in client.subscribeThreadAgents(environmentID: environmentID, threadID: threadID) {
                // Asked again with each change, since the connection's rights can arrive after it.
                let canStop = (try? await client.canStopThreadAgents(environmentID: environmentID)) ?? false
                guard !Task.isCancelled else { return }
                receiveAgents(roster, canStop: canStop)
            }
        } catch is CancellationError {
            return
        } catch {
            guard !Task.isCancelled else { return }
            receiveAgents(nil)
        }
    }

    private func followTabs(threadID: String, service: any RemoteBrowserServiceProtocol) async {
        do {
            let tabs = try await service.listTabs(threadId: threadID)
            guard !Task.isCancelled else { return }
            receiveTabs(tabs)
        } catch is CancellationError {
            return
        } catch {
            guard !Task.isCancelled else { return }
        }
        guard !Task.isCancelled else { return }
        for await tabs in service.tabUpdates(threadId: threadID) {
            guard !Task.isCancelled else { return }
            receiveTabs(tabs)
        }
    }

    /// A read that failed says nothing about devices. It is tried again soon, and less often while it keeps failing.
    private var nextDevicePause: Duration {
        if failedDeviceReads > 0 {
            return min(idleDevicePollInterval, devicePollInterval * (1 << min(failedDeviceReads - 1, 8)))
        }
        return devicePreviewCount > 0 ? devicePollInterval : idleDevicePollInterval
    }

    private func readDevicesOnReturn() async {
        for await _ in NotificationCenter.default.notifications(named: foregroundNotification).map({ _ in () }) {
            guard !Task.isCancelled else { return }
            failedDeviceReads = 0
            readsDevicesAgain = true
            devicePause?.cancel()
        }
    }

    private func pollDevices(threadID: String, client: any DevicePreviewClientProtocol) async {
        failedDeviceReads = 0
        while !Task.isCancelled {
            readsDevicesAgain = false
            do {
                let snapshot = try await client.loadSnapshot(threadId: threadID)
                guard !Task.isCancelled else { return }
                receiveDevices(snapshot, threadId: threadID)
                failedDeviceReads = 0
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled else { return }
                receiveDevices(nil, threadId: threadID)
                failedDeviceReads += 1
            }
            if readsDevicesAgain { continue }
            let pause = Task { [clock, interval = nextDevicePause] in _ = try? await clock.sleep(for: interval) }
            devicePause = pause
            await withTaskCancellationHandler { await pause.value } onCancel: { pause.cancel() }
        }
    }
}

/// The floating working control over the composer: 12B's capsule and scroll-to-end circle, centered, its bottom
/// `bottomGap` above the composer's top edge (RN `top: -CONTROL_OVERLAY_OFFSET`).
struct ThreadFloatingControlBand: View {
    let state: FloatingControlState
    let actions: FloatingControlActions
    /// How far an open composer menu lifts the control (RN `floatingControlLift`), a move, not coverage.
    var lift: CGFloat = 0
    /// The capsule's measured height (P18B-06).
    var onCapsuleHeight: (CGFloat) -> Void = { _ in }
    var capsuleHeight: CGFloat = ThreadFloatingControlLogic.controlHeight
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        // The feed keeps the coverage only while the capsule shows (RN `floatingCoverageTarget`); the control itself
        // floats over the band, so the scroll-to-end circle alone does not lift the resting floor.
        let reserves = ThreadFloatingControlLogic.reservesCoverage(state, hasStatus: false)
        Color.clear
            .allowsHitTesting(false)
            .frame(maxWidth: .infinity)
            .frame(height: reserves ? ThreadFloatingControlLogic.coverage(capsuleHeight: capsuleHeight) : 0)
            .overlay(alignment: .bottom) {
                capsule
                    .onGeometryChange(for: CGFloat.self, of: { $0.size.height }, action: onCapsuleHeight)
                    .padding(.bottom, ThreadFloatingControlLogic.bottomGap)
                    .fixedSize(horizontal: false, vertical: true)
                    .offset(y: -lift)
            }
            .animation(reduceMotion ? nil : .easeOut(duration: 0.24), value: state)
            .animation(reduceMotion ? nil : .easeOut(duration: 0.24), value: reserves)
            .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: lift)
    }

    private var capsule: some View { SubagentFloatingCapsuleView(state: state, actions: actions) }
}

extension ThreadComposerColumn {
    /// The column with room kept above the pending card for the floating band (P16N-02), the reserve first so the three
    /// slots stay trailing closures.
    init(
        pendingTopReserve: CGFloat,
        pendingMaxHeight: CGFloat = ThreadPendingRequestsLayout.maxHeight,
        @ViewBuilder feed: @escaping () -> Feed,
        @ViewBuilder pending: @escaping () -> Pending,
        @ViewBuilder composer: @escaping () -> Composer
    ) {
        self.init(
            feed: feed,
            pending: pending,
            composer: composer,
            pendingTopReserve: pendingTopReserve,
            pendingMaxHeight: pendingMaxHeight
        )
    }
}
