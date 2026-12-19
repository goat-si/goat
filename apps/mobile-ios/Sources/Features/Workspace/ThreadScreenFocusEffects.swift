import SwiftUI

/// What the thread screen does while it is focused, from RN's thread screen. The hook is one line in
/// `ThreadDetailView` (`.threadScreenFocusEffects(viewModel:isDraft:)`).
/// - The visit: showing the thread marks it read and clears Woke, and later updates are visited too (`ThreadDetailScreen.tsx:1227-1233`).
///   RN mounts the tracker with the screen, so it keeps its state while another screen covers the thread.
/// - The Pen active scope: claimed while focused, released on blur (`ThreadPenFocusScope.tsx`).
/// - The return landing: a return to a thread that changed lands at the newest message (`useThreadFeedReturnLanding.ts:173-178`).
///   RN keeps the covered screen live; native refreshes the uncovered thread in place, and that refresh is the catch-up.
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
    private var isCatchingUp = false
    private var refreshTask: Task<Void, Never>?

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
        }
        guard !isDraft else { return }
        if let surface = viewModel.client as? any ThreadFocusSurfaceClient {
            surfaceClaim = claims.claim(surface, threadID: viewModel.threadID, machineID: viewModel.machineID)
        }
        if visit == nil, let list = ThreadListClientResolver.resolve(viewModel.client) {
            let tracker = ThreadVisitTracker(clock: clock, visit: Self.recordVisit(list: list, threadID: viewModel.threadID))
            visit = tracker
            tracker.start(Self.visitShell(viewModel))
        }
    }

    func lose() {
        guard isFocused else { return }
        isFocused = false
        returnLanding?.leave(.screen)
        if let surfaceClaim {
            claims.release(surfaceClaim)
            self.surfaceClaim = nil
        }
    }

    func appLeft() { returnLanding?.leave(.app) }
    func appReturned() { returnLanding?.returned(.app) }
    func shellChanged(_ viewModel: ThreadDetailViewModel) { visit?.shellChanged(Self.visitShell(viewModel)) }
    func tailChanged() { returnLanding?.tailChanged() }
    /// The reader scrolled or jumped to a find match: their own move wins over the return.
    func readerMoved() { returnLanding?.cancel() }

    private func refreshOnReturn(_ viewModel: ThreadDetailViewModel) {
        refreshTask?.cancel()
        isCatchingUp = true
        returnLanding?.catchingUpChanged()
        refreshTask = Task { [weak self, weak viewModel] in
            await viewModel?.refreshSilently(afterSave: false)
            guard let self else { return }
            self.isCatchingUp = false
            self.returnLanding?.catchingUpChanged()
        }
    }

    /// RN `threadEnvironment.visit` at the later of the update and the wake (`threadVisitTracker.ts:11-33`), then the list reloads.
    /// RN reports no failure to the person (`threadVisits.ts` `reportFailure: false`).
    private static func recordVisit(
        list: any ThreadListActionsClient,
        threadID: String
    ) -> @MainActor (ThreadVisitTracker.Shell) async -> Bool {
        { shell in
            let lifecycle = try? await list.loadThreadListLifecycle(threadIDs: [threadID])
            let visitedAt = ThreadVisitTracker.visitedAt(
                updatedAt: shell.updatedAt,
                wokeAt: lifecycle?.lifecycle(for: threadID).wokeAt
            )
            do {
                try await list.markThreadRead(threadID: threadID, visitedAt: visitedAt)
            } catch {
                GoatCoreLog.info("Thread visit not recorded for \(threadID): \(error.localizedDescription)")
                return false
            }
            // The same signal a host update sends: the workspace reloads, and the Threads list with it.
            NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
            return true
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
                case .active: focus.appReturned()
                default: break
                }
            }
            .onChange(of: ThreadScreenFocusState.visitShell(viewModel)) { _, _ in focus.shellChanged(viewModel) }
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
