import SwiftUI

/// What the thread screen does while it is focused, from RN's thread screen. The hook is one line in
/// `ThreadDetailView` (`.threadScreenFocusEffects(viewModel:isDraft:)`).
/// - The visit: showing the thread marks it read and clears Woke, and later updates are visited too (`ThreadDetailScreen.tsx:1227-1233`).
///   RN mounts the tracker with the screen, so it keeps its state while another screen covers the thread.
/// - The Pen active scope: claimed while focused, released on blur (`ThreadPenFocusScope.tsx`).
/// - The return landing: a return to a thread that changed lands at the newest message (`useThreadFeedReturnLanding.ts:173-178`).
///   RN keeps the covered screen live; native refreshes the uncovered thread in place, and that refresh is the catch-up.
/// - The live feed: a thread whose messages are held already is read again and its feed opened anew on every entry, also by a
///   newly pushed screen. The view model outlives its screen, and nothing passed it events while no screen showed the thread.
/// - A relayed thread's machine: held linked while the thread is shown (`useRelayedThreadMachineInterest.ts`).
/// RN's `viewLiveThread` (`ThreadComposer.tsx:651-663`) moves an open voice call to the focused thread; the native app has no voice
/// call, so there is nothing for it to move.
@MainActor
final class ThreadScreenFocusState {
    private let clock: any ThreadFocusClock
    private let claims: ThreadFocusSurfaceClaims
    private(set) var returnLanding: ThreadFeedReturnTracker?
    private(set) var visit: ThreadVisitTracker?
    private var surfaceClaim: UUID?
    private var isFocused = false
    private var isAppAway = false
    private var isDraftSession = false
    private var isCatchingUp = false
    private var refreshGeneration: UInt64 = 0
    private var refreshTask: Task<Void, Never>?
    private var wakeTask: Task<Void, Never>?
    private var wakeTimer: ThreadFocusTimer?
    private var interestKey: String?
    private var interestTask: Task<Void, Never>?
    private var interest: (client: LiveGoatCoreClient, token: UUID)?

    init(clock: any ThreadFocusClock = ThreadFocusSystemClock.shared, claims: ThreadFocusSurfaceClaims = .shared) {
        self.clock = clock
        self.claims = claims
    }

    static func visitShell(_ viewModel: ThreadDetailViewModel) -> ThreadVisitTracker.Shell? {
        guard case .loaded(let detail) = viewModel.loadState else { return nil }
        return ThreadVisitTracker.Shell(updatedAt: detail.summary.updatedAt, isRunning: detail.summary.runState == .running)
    }

    func gain(viewModel: ThreadDetailViewModel, isDraft: Bool, landAtLatest: @escaping @MainActor () -> Void) {
        guard !isFocused else { return }
        isFocused = true
        isDraftSession = isDraft
        if let returnLanding {
            returnLanding.returned(.screen)
            if viewModel.isDetailLoaded { refreshOnReturn(viewModel) }
        } else {
            let tracker = ThreadFeedReturnTracker(
                clock: clock,
                tail: { [weak viewModel] in viewModel.map(ThreadFeedReturnTracker.tailSignature) ?? "" },
                catchingUp: { [weak self] in self?.isCatchingUp ?? false },
                landAtLatest: landAtLatest
            )
            returnLanding = tracker
            tracker.open()
            // The first load belongs to the screen's task.
            if !isDraft, viewModel.holdsNewestPage { refreshOnReturn(viewModel) }
        }
        guard !isDraft else { return }
        holdMachineInterest(viewModel)
        if let surface = viewModel.client as? any ThreadFocusSurfaceClient {
            surfaceClaim = claims.claim(surface, threadID: viewModel.threadID, machineID: viewModel.machineID)
            // After the claim: the transport drops the text of a thread that is not the active surface.
            if viewModel.holdsNewestPage { surface.renewThreadSubscription(threadID: viewModel.threadID, machineID: viewModel.machineID) }
        }
        // A tracker stopped because the client lacked the read call starts again on the next focus, so a client that
        // gains the call (a reconnect, a host update) is visited.
        if visit?.isActive != true, let list = ThreadListClientResolver.resolve(viewModel.client) {
            let tracker = ThreadVisitTracker(clock: clock, visit: Self.recordVisit(list: list, threadID: viewModel.threadID))
            visit = tracker
            tracker.start(Self.visitShell(viewModel))
        }
        if let list = ThreadListClientResolver.resolve(viewModel.client) {
            scheduleWake(list: list, threadID: viewModel.threadID)
        }
    }

    func lose() {
        guard isFocused else { return }
        isFocused = false
        cancelPendingFocusTasks()
        releaseMachineInterest()
        returnLanding?.leave(.screen)
        if let surfaceClaim {
            claims.release(surfaceClaim)
            self.surfaceClaim = nil
        }
    }

    func appLeft() {
        cancelPendingFocusTasks()
        releaseMachineInterest()
        returnLanding?.leave(.app)
        isAppAway = true
    }
    func appReturned(_ viewModel: ThreadDetailViewModel) {
        let wasAway = isAppAway
        isAppAway = false
        returnLanding?.returned(.app)
        guard isFocused else { return }
        if !isDraftSession { holdMachineInterest(viewModel) }
        // The transport dropped the text written so far when the app left. A connection that ended meanwhile brings its own feed.
        if wasAway, surfaceClaim != nil, viewModel.holdsNewestPage {
            (viewModel.client as? any ThreadFocusSurfaceClient)?
                .renewThreadSubscription(threadID: viewModel.threadID, machineID: viewModel.machineID)
        }
        if viewModel.isDetailLoaded {
            refreshOnReturn(viewModel)
        }
        if !isDraftSession, let list = ThreadListClientResolver.resolve(viewModel.client) {
            scheduleWake(list: list, threadID: viewModel.threadID)
        }
    }
    func shellChanged(_ viewModel: ThreadDetailViewModel) {
        visit?.shellChanged(Self.visitShell(viewModel))
        // A thread found through the fleet is known to be relayed only once its detail loaded.
        if isFocused, !isDraftSession { holdMachineInterest(viewModel) }
    }

    /// The same screen now shows another thread.
    func threadChanged(_ viewModel: ThreadDetailViewModel) {
        guard isFocused, !isDraftSession, interestKey != viewModel.loadTaskKey else { return }
        releaseMachineInterest()
        holdMachineInterest(viewModel)
    }

    /// Resolving the live client is asynchronous, so the hold is dropped if the screen left or changed meanwhile.
    private func holdMachineInterest(_ viewModel: ThreadDetailViewModel) {
        let key = viewModel.loadTaskKey
        guard !isAppAway, interest == nil, interestTask == nil else { return }
        interestKey = key
        let threadID = viewModel.threadID, machineID = viewModel.machineID
        let access = ThreadDetailLiveAccess.states.state(for: viewModel), client = viewModel.client
        interestTask = Task { [weak self] in
            let live = await access.resolve(client)
            guard !Task.isCancelled, let self, self.interestKey == key else { return }
            self.interestTask = nil
            guard let live, let token = live.holdThreadMachineInterest(threadID: threadID, machineID: machineID) else { return }
            self.interest = (live, token)
        }
    }

    private func releaseMachineInterest() {
        interestTask?.cancel()
        interestTask = nil
        interestKey = nil
        if let interest { interest.client.releaseThreadMachineInterest(interest.token) }
        interest = nil
    }
    func tailChanged() { returnLanding?.tailChanged() }
    /// The reader scrolled or jumped to a find match: their own move wins over the return.
    func readerMoved() { returnLanding?.cancel() }

    private func cancelPendingFocusTasks() {
        refreshGeneration &+= 1
        refreshTask?.cancel()
        refreshTask = nil
        if isCatchingUp {
            isCatchingUp = false
            returnLanding?.catchingUpChanged()
        }
        wakeTask?.cancel()
        wakeTask = nil
        wakeTimer?.cancel()
        wakeTimer = nil
    }

    private func refreshOnReturn(_ viewModel: ThreadDetailViewModel) {
        refreshGeneration &+= 1
        let gen = refreshGeneration
        refreshTask?.cancel()
        isCatchingUp = true
        returnLanding?.catchingUpChanged()
        refreshTask = Task { [weak self, weak viewModel] in
            await viewModel?.refreshShowingSync()
            guard let self, !Task.isCancelled, self.refreshGeneration == gen else { return }
            self.refreshTask = nil
            self.isCatchingUp = false
            self.returnLanding?.catchingUpChanged()
        }
    }

    /// RN schedules a refresh of the visited shell for a snooze that ends while the thread is shown, so the wake is
    /// visited when it takes effect (`threadVisitTracker.ts:8-27`).
    private func scheduleWake(list: any ThreadListActionsClient, threadID: String) {
        wakeTask?.cancel()
        wakeTimer?.cancel()
        wakeTimer = nil
        wakeTask = Task { [weak self] in
            let snapshot: ThreadListLifecycleSnapshot
            do {
                snapshot = try await list.loadThreadListLifecycle(threadIDs: [threadID])
            } catch is CancellationError {
                return
            } catch {
                GoatCoreLog.info("Thread wake schedule skipped for \(threadID): \(error.localizedDescription)")
                return
            }
            guard !Task.isCancelled,
                  let self,
                  self.isFocused,
                  let wake = snapshot.lifecycle(for: threadID).snoozedUntil else { return }
            let delay = wake.timeIntervalSince(self.clock.now)
            guard delay > 0 else { return }
            self.wakeTimer?.cancel()
            self.wakeTimer = self.clock.schedule(after: delay + 0.05) { [weak self] in
                guard let self, self.isFocused else { return }
                self.wakeTimer = nil
                self.visit?.woke(at: wake)
            }
        }
    }

    /// RN `threadEnvironment.visit` at the later of the update and the wake (`threadVisitTracker.ts:11-33`), then the list reloads.
    /// RN reports no failure to the person (`threadVisits.ts` `reportFailure: false`). A client that does not serve the
    /// read call stops the tracker, as the Threads tab offers no read action then (`ThreadListLifecycleSnapshot.calls`).
    private static func recordVisit(
        list: any ThreadListActionsClient,
        threadID: String
    ) -> @MainActor (Date?) async -> ThreadVisitTracker.VisitResult {
        { visitTime in
            let snapshot: ThreadListLifecycleSnapshot
            do {
                snapshot = try await list.loadThreadListLifecycle(threadIDs: [threadID])
            } catch {
                GoatCoreLog.info("Thread visit not recorded for \(threadID): \(error.localizedDescription)")
                return .failed
            }
            guard snapshot.calls.contains(.markRead) else { return .unsupported }
            let visitedAt = ThreadVisitTracker.visitedAt(updatedAt: visitTime, wokeAt: snapshot.lifecycle(for: threadID).wokeAt)
            do {
                try await list.markThreadRead(threadID: threadID, visitedAt: visitedAt)
            } catch {
                GoatCoreLog.info("Thread visit not recorded for \(threadID): \(error.localizedDescription)")
                return .failed
            }
            // The same signal a host update sends: the workspace reloads, and the Threads list with it.
            NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
            return .recorded
        }
    }
}

struct ThreadScreenFocusEffects: ViewModifier {
    let viewModel: ThreadDetailViewModel
    let isDraft: Bool
    @Environment(\.scenePhase) private var scenePhase
    @State private var focus = ThreadScreenFocusState()

    func body(content: Content) -> some View {
        content
            .onAppear {
                let model = viewModel
                focus.gain(viewModel: model, isDraft: isDraft) { [weak model] in model?.markJumpedToBottom() }
            }
            .onDisappear { focus.lose() }
            .onChange(of: scenePhase) { _, phase in
                switch phase {
                case .background: focus.appLeft()
                case .active: focus.appReturned(viewModel)
                default: break
                }
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveThreadDidChange)
                    .receive(on: DispatchQueue.main)
            ) { notification in
                guard !isDraft else { return }
                viewModel.handleLiveThreadNotification(notification.userInfo)
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatPendingOutboxDidChange)
                    .receive(on: DispatchQueue.main)
            ) { notification in
                guard !isDraft else { return }
                viewModel.handlePendingOutboxNotification(notification.userInfo)
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                    .receive(on: DispatchQueue.main)
            ) { _ in
                guard !isDraft else { return }
                viewModel.handleLiveWorkspaceDidChangeNotification()
            }
            .onChange(of: ThreadScreenFocusState.visitShell(viewModel)) { _, _ in focus.shellChanged(viewModel) }
            .onChange(of: viewModel.loadTaskKey) { _, _ in focus.threadChanged(viewModel) }
            .onChange(of: ThreadFeedReturnTracker.tailSignature(viewModel)) { _, _ in focus.tailChanged() }
            .onChange(of: viewModel.scrollState.isUserDragging) { _, dragging in
                if dragging { focus.readerMoved() }
            }
            .onChange(of: viewModel.scrollState.findReveals) { _, _ in focus.readerMoved() }
    }
}

extension View {
    /// The thread screen's focus effects (`ThreadScreenFocusState`).
    func threadScreenFocusEffects(viewModel: ThreadDetailViewModel, isDraft: Bool) -> some View {
        modifier(ThreadScreenFocusEffects(viewModel: viewModel, isDraft: isDraft))
    }
}
