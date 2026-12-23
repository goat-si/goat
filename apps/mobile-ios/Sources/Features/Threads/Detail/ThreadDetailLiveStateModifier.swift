import SwiftUI

/// Per-thread state for controls that live outside `ThreadDetailViewModel`'s own file, released with the view model.
@MainActor
final class ThreadDetailSideStates<State: AnyObject> {
    private let table = NSMapTable<ThreadDetailViewModel, State>.weakToStrongObjects()
    private let make: @MainActor () -> State

    init(_ make: @escaping @MainActor () -> State) { self.make = make }

    func state(for viewModel: ThreadDetailViewModel) -> State {
        if let existing = table.object(forKey: viewModel) { return existing }
        let created = make()
        table.setObject(created, forKey: viewModel)
        return created
    }
}

/// The live client behind this thread's client, once it was resolved. Never opens the store on the main thread's first frame.
@MainActor
final class ThreadDetailLiveAccess {
    static let states = ThreadDetailSideStates { ThreadDetailLiveAccess() }
    private(set) weak var client: LiveGoatCoreClient?

    func resolve(_ client: any GoatCoreClientProtocol) async -> LiveGoatCoreClient? {
        if let known = self.client { return known }
        self.client = try? await mobileLiveClient(client)
        return self.client
    }
}

/// Keeps the thread's branch, queue hold and context usage state current while its screen is shown, and hosts the edit sheet.
struct ThreadDetailLiveStateModifier: ViewModifier {
    let viewModel: ThreadDetailViewModel
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase

    /// Starts the watch again when the thread's machine or connection changes. The watch itself takes every later answer.
    private var branchSupportKey: String {
        "\(viewModel.loadTaskKey)|\(viewModel.isDetailLoaded)|\(viewModel.isMachineOffline)|\(viewModel.connection.phase)"
    }

    private var missingBranchKey: String? {
        viewModel.branchState.projection.isActiveBranchMissing ? "\(viewModel.loadTaskKey)|\(viewModel.oldestHistorySeq ?? 0)" : nil
    }

    private var queueHoldKey: String {
        "\(viewModel.loadTaskKey)|\(viewModel.canHoldQueue)|\(viewModel.queueRevision ?? 0)"
    }

    func body(content: Content) -> some View {
        content
            .task(id: viewModel.loadTaskKey) {
                await viewModel.refreshBranchProjection()
                await viewModel.refreshContextUsage()
            }
            .task(id: branchSupportKey) { await viewModel.refreshBranchSupport(keepsWatching: true) }
            .task(id: missingBranchKey) { await viewModel.loadActiveBranch() }
            .task(id: queueHoldKey) { await viewModel.refreshQueueHold() }
            .onChange(of: viewModel.loadState) { _, _ in
                viewModel.applyBranchProjection()
                viewModel.applyContextUsage()
            }
            .onChange(of: scenePhase) { _, phase in
                guard phase == .active else { return }
                Task { await viewModel.refreshQueueHold() }
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveThreadUsageDidChange).receive(on: DispatchQueue.main)
            ) { notification in
                guard let event = notification.userInfo?["event"] as? HostThreadUsageEvent else { return }
                viewModel.handleContextUsageEvent(event)
            }
            .sheet(isPresented: Binding(
                get: { viewModel.branchState.pendingRewindRunID != nil },
                set: { if !$0 { viewModel.cancelRewindEdit() } }
            )) {
                ThreadBranchEditSheetView(viewModel: viewModel)
                    .environment(\.goatPalette, palette)
            }
    }
}
