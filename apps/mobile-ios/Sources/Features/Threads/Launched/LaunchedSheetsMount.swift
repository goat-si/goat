import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Keeps the jobs and the open sheet up to date, and presents the sheet over the thread list.
struct LaunchedSheetsMount: ViewModifier {
    let viewModel: ThreadsViewModel
    let workspace: WorkspaceViewModel
    let isTabActive: Bool
    let destinations: ThreadsTabDestinations
    let refresh: @MainActor () async -> Void
    let onOpenThread: (ThreadSummary) -> Void
    @Environment(\.goatPalette) private var palette

    func body(content: Content) -> some View {
        @Bindable var sheets = viewModel.launchedSheets
        content
            .task(id: "\(isTabActive)|\(viewModel.liveLifecycleToken)|\(viewModel.hostRevision)") {
                guard isTabActive else { return }
                await viewModel.syncLaunched(client: workspace.client)
            }
            .onReceive(NotificationCenter.default.publisher(for: .goatLiveExternalJobsDidChange).receive(on: DispatchQueue.main)) {
                sheets.jobsChanged($0)
            }
            .sheet(item: $sheets.open) { sheet in
                LaunchedSheetContent(
                    sheet: sheet, viewModel: viewModel, workspace: workspace, destinations: destinations, refresh: refresh,
                    onOpenThread: { thread in
                        sheets.open = nil
                        onOpenThread(thread)
                    }
                )
                .environment(\.goatPalette, palette)
            }
    }
}

/// The real sheet with the rows of the thread list and the request cards of the Inbox.
struct LaunchedSheetContent: View {
    let sheet: LaunchedSheetsStore.Sheet
    let viewModel: ThreadsViewModel
    let workspace: WorkspaceViewModel
    let destinations: ThreadsTabDestinations
    let refresh: @MainActor () async -> Void
    let onOpenThread: (ThreadSummary) -> Void
    /// How many groups lie under this one.
    var depth = 0
    @State private var inbox = InboxViewModel()
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL

    var body: some View {
        Group {
            switch sheet {
            case .group(let model): group(model)
            case .job(let model): job(model)
            case .pastJobs(let model): pastJobs(model)
            }
        }
        .modifier(ThreadsDialogs(viewModel: viewModel, client: workspace.client, refresh: refresh, isOnTop: isOnTop))
    }

    /// False for a sheet under another one that was opened from it.
    private var isOnTop: Bool {
        switch sheet {
        case .pastJobs: viewModel.launchedSheets.pastJob == nil
        case .group: viewModel.launchedSheets.inside.count <= depth
        case .job: true
        }
    }

    /// Closes every sheet, before something opens under them.
    private func close() { viewModel.launchedSheets.open = nil }

    private func pastJobs(_ model: PastJobsModel) -> some View {
        @Bindable var sheets = viewModel.launchedSheets
        return PastJobsSheetView(
            model: model, machineName: { id in workspace.machines.first { $0.id == id }?.name },
            onOpen: { viewModel.openPastJobSheet($0, client: workspace.client) }, onClose: close
        )
        .sheet(item: $sheets.pastJob) { job in
            LaunchedSheetContent(
                sheet: .job(job), viewModel: viewModel, workspace: workspace, destinations: destinations, refresh: refresh, onOpenThread: onOpenThread
            )
            .environment(\.goatPalette, palette)
        }
    }

    private func group(_ model: GroupSheetModel) -> some View {
        let sheets = viewModel.launchedSheets
        return GroupSheetView(
            model: model, row: threadRow,
            onOpenGroup: { viewModel.openInsideGroupSheet($0.thread, counts: $1, client: workspace.client) },
            onMarkAllRead: { Task { await viewModel.markGroupRead(model, client: workspace.client, refresh: refresh) } },
            onClose: { if depth == 0 { close() } else { sheets.closeInside(from: depth - 1) } }
        )
        .sheet(item: Binding(
            get: { sheets.inside.indices.contains(depth) ? sheets.inside[depth] : nil }, set: { if $0 == nil { sheets.closeInside(from: depth) } }
        )) { inner in
            LaunchedSheetContent(
                sheet: .group(inner), viewModel: viewModel, workspace: workspace, destinations: destinations, refresh: refresh,
                onOpenThread: onOpenThread, depth: depth + 1
            )
            .environment(\.goatPalette, palette)
        }
    }

    private func job(_ model: JobSheetModel) -> some View {
        JobSheetView(
            model: model, requests: { JobSheetModel.requests(of: $0, in: workspace.inboxItems) }, row: threadRow, request: request,
            onOpenPullRequest: { pull in
                guard let url = URL(string: pull.url) else { return }
                close()
                let context = InAppWebLinkContext(environmentID: model.environmentID)
                if !workspace.openWebLink(url, context: context, openExternal: { openURL($0) }) { openURL(url) }
            },
            onOpenArtifact: { artifact in
                close()
                destinations.openRoute(ArtifactViewerDestination.route(for: ArtifactViewerRoute(
                    machineID: model.environmentID, machineLabel: workspace.machines.first { $0.id == model.environmentID }?.name ?? "",
                    artifactID: artifact.artifactId
                )))
            },
            onMarkAllRead: { Task { await viewModel.markJobRead(model) } },
            onClose: { if viewModel.launchedSheets.pastJob === model { viewModel.launchedSheets.pastJob = nil } else { close() } }
        )
        // An answer that waits for Undo goes out when the sheet closes, as when the Inbox closes.
        .onDisappear { Task { await inbox.inboxHidden() } }
    }

    private func request(_ item: InboxDecisionItem) -> some View {
        let route = InboxViewModel.threadRoute(of: item)
        return InboxExpandedBody(
            viewModel: inbox, item: item, queue: [item], routes: .workspaceDefault(workspace), client: workspace.client,
            onRefresh: { await workspace.refresh() },
            onOpenThread: {
                close()
                workspace.openThread(id: route.threadID, machineID: route.machineID)
            },
            presentation: .focus
        )
    }

    private func threadRow(_ thread: LaunchedThread, isDivided: Bool) -> some View {
        let row = ThreadListRowModel(
            thread: thread.thread, lifecycle: thread.lifecycle, variant: .card, snoozed: false, pinned: thread.thread.isPinned,
            canMoveUp: false, canMoveDown: false, hasLaunchGroup: false
        )
        // Actions need a thread that the list holds too.
        let isHeld = thread.isListed
        let context = viewModel.rowActionContext(for: row, destinations: destinations, client: workspace.client)
        return ThreadRowView(
            row: row, swipe: isHeld ? ThreadRowActionResolver.swipe(context) : ThreadRowSwipe(primary: nil, snooze: nil),
            menu: isHeld ? ThreadRowActionResolver.menu(context) : [], showsPreview: false,
            snoozeWakeLabel: nil, showsMachineLabel: workspace.machines.count > 1,
            isMachineOnline: ThreadRowView.isMachineOnline(thread.thread.machineID, in: workspace.machines),
            machineReachability: ThreadRowView.machineReachability(thread.thread.machineID, in: workspace.machines),
            canDismissWoke: isHeld && context.canDismissWoke,
            showsTrailingDivider: isDivided, onOpen: { onOpenThread(thread.thread) },
            onAction: { action in
                Task {
                    await viewModel.perform(action, on: row, client: workspace.client, destinations: destinations, refresh: refresh)
                    await viewModel.syncLaunched(client: workspace.client)
                }
            }
        )
        .equatable()
    }
}
