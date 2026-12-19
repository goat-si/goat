import SwiftUI

/// The Threads tab: RN `ThreadsTabHeader` + `PhoneThreadsHome` + `HomeThreadList` (`HomeScreen.tsx:233-1113`).
public struct ThreadsTabView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Bindable public var workspace: WorkspaceViewModel
    private let destinationsOverride: ThreadsTabDestinations?
    @State private var viewModel = ThreadsViewModel()
    @State private var scrollOffset = ThreadsScrollOffsetHandle()
    @State private var scrollTarget: CGFloat?

    public init(workspace: WorkspaceViewModel, destinations: ThreadsTabDestinations? = nil) {
        self.workspace = workspace
        self.destinationsOverride = destinations
    }

    /// Starts on a prepared view model (previews and snapshot evidence of states reached by gestures).
    init(workspace: WorkspaceViewModel, destinations: ThreadsTabDestinations? = nil, viewModel: ThreadsViewModel) {
        self.workspace = workspace
        self.destinationsOverride = destinations
        self._viewModel = State(initialValue: viewModel)
    }

    private var destinations: ThreadsTabDestinations {
        destinationsOverride ?? .workspaceDefaults(workspace)
    }

    private var threads: [ThreadSummary] { viewModel.allThreads(snapshot: workspace.snapshot) }
    private var machines: [MachineSummary] { workspace.snapshot?.machines ?? [] }
    /// RN: enabled and connected environments (`ThreadsTerminalsView.tsx:30-40`).
    var connectedMachineIDs: Set<String> { Set(machines.filter { $0.status.countsAsOnline }.map(\.id)) }

    public var body: some View {
        let layout = viewModel.layout(threads: threads, selectedThreadID: workspace.selectedThreadID)
        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: viewModel.isSearchPresented ? "xmark" : "magnifyingglass",
                trailingAccessibilityLabel: viewModel.isSearchPresented ? "Cancel search" : "Search threads",
                onAccountTap: { workspace.presentAccountMenu() },
                onTrailingTap: toggleSearch
            ) {
                WorkspaceCompactBrandTitle(
                    connectionSubtitle: quietConnectionSubtitle,
                    isDegraded: workspace.connectionIsDegraded,
                    onStatusTap: workspace.openEnvironmentSettingsAction
                )
            }
            if viewModel.isSearchPresented {
                ThreadsSearchField(text: $viewModel.searchQuery)
            }
            filterRow
            if viewModel.showsTerminalsRoster(terminalRouteAvailable: destinations.openTerminal != nil) {
                terminals
            } else {
                list(layout)
            }
        }
        .background(palette.screen.color)
        .overlay(alignment: .bottom) { undoToast }
        .modifier(ThreadsDialogs(viewModel: viewModel, client: workspace.client, refresh: refreshAll))
        .onChange(of: layout.priorityThreadIDs) { _, ids in viewModel.notePriorityRows(ids) }
        .onChange(of: viewModel.searchQuery) { _, _ in Task { await viewModel.runSearch(using: workspace.client) } }
        .onChange(of: workspace.pendingThreadsComposeNonce) { _, _ in consumeCompose() }
        .task(id: destinations.openTerminal != nil) {
            // Without the ThreadTerminal route there is no roster, so a session's Terminals choice reads as All.
            if destinations.openTerminal == nil && viewModel.showsTerminals { viewModel.toggleTerminals() }
        }
        .onChange(of: machines.map(\.id)) { _, ids in viewModel.invalidateForMachineChange(validMachineIDs: Set(ids)) }
        .task(id: threads.map(\.id)) { await viewModel.loadLifecycle(threads: threads, client: workspace.client) }
        .task(id: viewModel.nextSnoozeWake(threads: threads)) {
            // RN arms a timer for the earliest snooze so the row wakes on time (`HomeScreen.tsx:525-540`).
            guard let wake = viewModel.nextSnoozeWake(threads: threads) else { return }
            try? await Task.sleep(for: .seconds(max(0, wake.timeIntervalSinceNow) + 0.05))
            if !Task.isCancelled { viewModel.snoozeWakeReached() }
        }
        .task {
            consumeCompose()
            await viewModel.loadTerminals(client: workspace.client)
        }
    }

    // MARK: Header and filters

    private func toggleSearch() {
        withAnimation(.snappy(duration: 0.2)) {
            if viewModel.isSearchPresented {
                scrollTarget = viewModel.cancelSearch()
            } else {
                viewModel.openSearch(entryOffset: scrollOffset.offset)
            }
        }
    }

    private var filterRow: some View {
        let selectedName = viewModel.selectedMachineID.map { id in machines.first { $0.id == id }?.name ?? id }
        let terminalRoute = destinations.openTerminal != nil
        return ThreadsFilterRow(
            machines: machines,
            selectedMachineName: selectedName,
            needsYouCount: workspace.needsYouCount,
            terminalsCount: viewModel.terminalsLoaded
                ? ThreadsTerminalsModel.chipCount(viewModel.scopedTerminalSessions(connectedMachineIDs: connectedMachineIDs)) : nil,
            showsTerminalsChip: viewModel.showsTerminalsChip(terminalRouteAvailable: terminalRoute),
            terminalsSelected: viewModel.showsTerminalsRoster(terminalRouteAvailable: terminalRoute),
            projects: viewModel.projectOptions(from: threads),
            selectedProject: viewModel.selectedProjectName,
            showsReset: viewModel.showsResetFilters,
            onMachines: destinations.openMachines,
            onToggleTerminals: { viewModel.toggleTerminals() },
            onSelectProject: { viewModel.selectProject($0) },
            onReset: { viewModel.resetFilters() }
        )
    }

    private var terminals: some View {
        let connected = machines.filter { machine in
            machine.status.countsAsOnline && (viewModel.selectedMachineID == nil || viewModel.selectedMachineID == machine.id)
        }
        return ThreadsTerminalsView(
            sessions: viewModel.scopedTerminalSessions(connectedMachineIDs: connectedMachineIDs),
            machines: connected,
            threadTitles: Dictionary(threads.map { ($0.id, $0.title) }, uniquingKeysWith: { first, _ in first }),
            onNewTerminal: destinations.newTerminal,
            onOpenTerminal: destinations.openTerminal
        )
        .refreshable { await viewModel.loadTerminals(client: workspace.client) }
    }

    // MARK: List

    @ViewBuilder
    private func list(_ layout: ThreadListLayout) -> some View {
        if case .loaded(let snapshot) = workspace.loadState, layout.hasAnyThreads || snapshot.hasMoreThreads {
                List {
                    // RN DecisionInboxRow heads the split-view thread sidebar (ThreadNavigationSidebar.tsx:775).
                    if workspace.navigator.usesColumns {
                        DecisionInboxRow(workspace: workspace)
                            .listRowInsets(EdgeInsets())
                            .listRowSeparator(.hidden)
                            .listRowBackground(Color.clear)
                    }
                    ForEach(layout.items) { item in
                        itemView(item, layout: layout)
                            .threadsScrollOffset(scrollOffset)
                            .listRowInsets(EdgeInsets())
                            .listRowSeparator(.hidden)
                            .listRowBackground(palette.screen.color)
                    }
                    if layout.items.isEmpty, let empty = listEmpty() {
                        ThreadsMessageView(title: empty.title, detail: empty.detail,
                                           actionTitle: empty.offersNewThread && destinations.newThread != nil ? "New thread" : nil,
                                           onAction: destinations.newThread)
                            .listRowSeparator(.hidden)
                            .listRowBackground(palette.screen.color)
                    }
                    if viewModel.hasOlderThreads(snapshot: snapshot) && !viewModel.isSearchPresented {
                        olderThreadsRow(snapshot)
                            .listRowSeparator(.hidden)
                            .listRowBackground(palette.screen.color)
                    }
                }
                .listStyle(.plain)
                .scrollContentBackground(.hidden)
                .scrollIndicators(.hidden)
                .scrollDismissesKeyboard(.interactively)
                .refreshable {
                    // RN fires a light impact as the pull starts (`use-environment-pull-refresh.ts:38-41`).
                    viewModel.effects.lightImpact()
                    await refreshAll()
                }
                .onChange(of: scrollTarget) { _, target in
                    guard let target else { return }
                    scrollTarget = nil
                    // Restore after the full list replaces the search results in this update.
                    Task { @MainActor in
                        await Task.yield()
                        scrollOffset.restore(target)
                    }
                }
        } else {
            emptyState
        }
    }

    /// Older threads load as the end scrolls into view (native has no settled page count); a failed page shows
    /// RN's "Load failed · Retry" (`thread-list-v2-group-rows.tsx:140-142`).
    @ViewBuilder
    private func olderThreadsRow(_ snapshot: WorkspaceSnapshot) -> some View {
        if viewModel.olderLoadFailed {
            ThreadListRetryRow { Task { await viewModel.loadOlderThreads(snapshot: snapshot, client: workspace.client) } }
        } else {
            ProgressView()
                .frame(maxWidth: .infinity)
                .task { await viewModel.loadOlderThreads(snapshot: snapshot, client: workspace.client) }
        }
    }

    @ViewBuilder
    private func itemView(_ item: ThreadListItem, layout: ThreadListLayout) -> some View {
        switch item {
        case .priorityHeader(let count):
            ThreadListPriorityHeader(
                count: count,
                canMarkAllRead: false,
                canClearRead: viewModel.canClearRead(threads: threads),
                onMarkAllRead: {},
                onClearRead: { viewModel.clearReadThreads(threads: threads) }
            )
        case .threadsDivider:
            ThreadListSectionLabel(label: "Threads")
        case .shelfHeader(let shelf, let count, let expanded):
            ThreadListShelfHeader(shelf: shelf, count: count, expanded: expanded) { viewModel.toggleShelf(shelf) }
        case .showMore(let hidden, let canShowLess):
            ThreadListShowMoreRow(hidden: hidden, canShowLess: canShowLess,
                                  onMore: { viewModel.showMoreSettled() }, onLess: { viewModel.showLessSettled() })
        case .row(let row):
            rowView(row)
        }
    }

    private func rowView(_ row: ThreadListRowModel) -> some View {
        let context = ThreadRowActionContext(
            row: row,
            capabilities: viewModel.lifecycle.capabilities(forMachine: row.thread.machineID),
            calls: viewModel.lifecycle.calls,
            presets: viewModel.lifecycle.presets(forMachine: row.thread.machineID),
            workingShelfEnabled: viewModel.preferences.shelves.workingShelfEnabled,
            canOpenArrangement: destinations.arrangeThreads != nil,
            canStartThreadOnBranch: destinations.newThreadOnBranch != nil
        )
        let wake = row.lifecycle.snoozedUntil.map { snoozeWakeLabel(until: $0, now: Date(), calendar: .current) }
        return ThreadRowView(
            row: row,
            swipe: ThreadRowActionResolver.swipe(context),
            menu: ThreadRowActionResolver.menu(context),
            showsPreview: viewModel.isSearchPresented && !viewModel.searchQuery.isEmpty,
            snoozeWakeLabel: wake,
            onOpen: { open(row.thread) },
            onAction: { action in
                Task {
                    await viewModel.perform(action, on: row, client: workspace.client,
                                            destinations: destinations, refresh: refreshAll)
                }
            }
        )
    }

    private func open(_ thread: ThreadSummary) {
        workspace.openThread(id: thread.id, machineID: thread.machineID)
        // RN cancels search once the thread covers the list on a phone (`HomeRouteScreen.tsx:120-132`).
        if let anchor = viewModel.threadWillOpen(stackedLayout: horizontalSizeClass != .regular) {
            scrollTarget = anchor
        }
    }

    private func listEmpty() -> ThreadsListEmptyState? {
        let machineLabel = viewModel.selectedMachineID.map { id in machines.first { $0.id == id }?.name ?? "this environment" }
        return ThreadsListEmptyState.derive(
            query: viewModel.isSearchPresented ? viewModel.searchQuery : "",
            searchPending: viewModel.isSearchPending,
            searchFailed: viewModel.searchFailed,
            projectTitle: viewModel.selectedProjectName,
            machineLabel: machineLabel
        )
    }

    @ViewBuilder
    private var emptyState: some View {
        let state = ThreadsEmptyState.derive(loadState: workspace.loadState)
        if state.showsSkeleton {
            GoatLoadingSkeletonView(label: state.title, rowCount: 6)
        } else {
            ThreadsMessageView(title: state.title, detail: state.detail,
                               actionTitle: emptyAction(state) == nil ? nil : state.actionTitle,
                               actionSymbol: state.actionSymbol, onAction: emptyAction(state))
                .frame(maxHeight: .infinity)
        }
    }

    private func emptyAction(_ state: ThreadsEmptyState) -> (() -> Void)? {
        switch state.action {
        case .pair?, .manageMachines?: return destinations.addConnection
        case .retry?: return { Task { await refreshAll() } }
        case .newThread?: return destinations.newThread
        case nil: return nil
        }
    }

    @ViewBuilder
    private var undoToast: some View {
        if let notice = viewModel.undoNotice {
            ThreadsUndoToast(
                message: notice.message,
                onUndo: { Task { await viewModel.undo(client: workspace.client, refresh: refreshAll) } },
                onDismiss: { viewModel.dismissUndo() }
            )
            .transition(.move(edge: .bottom).combined(with: .opacity))
        }
    }

    // MARK: Data

    private func refreshAll() async {
        viewModel.resetOlderThreads()
        await workspace.refresh()
        await viewModel.loadLifecycle(threads: threads, client: workspace.client)
        await viewModel.loadTerminals(client: workspace.client)
    }

    private func consumeCompose() {
        guard workspace.consumePendingThreadsComposeRequest() else { return }
        switch viewModel.composeTarget(terminalRouteAvailable: destinations.openTerminal != nil) {
        case .newThread: destinations.newThread?()
        case .newTerminal: destinations.newTerminal?()
        }
    }

    /// Quiet connection subtitle shown only when connectivity is not healthy (`PHIL-02`).
    var quietConnectionSubtitle: String? {
        guard case .loaded(let snapshot) = workspace.loadState else { return nil }
        guard let active = snapshot.activeMachine else { return "Not paired" }
        switch active.status {
        // A degraded route still works: RN's pill stays silent while a connection is up.
        case .online, .degraded: return nil
        case .connecting: return "Connecting…"
        case .offline: return "\(active.name) · Offline"
        case .authExpired: return "\(active.name) · Sign in required"
        }
    }
}

/// Rename prompt, delete confirmation, failure alerts and the custom snooze sheet (`useThreadListActions.ts`).
private struct ThreadsDialogs: ViewModifier {
    @Bindable var viewModel: ThreadsViewModel
    let client: any GoatCoreClientProtocol
    let refresh: @MainActor () async -> Void
    @Environment(\.goatPalette) private var palette

    func body(content: Content) -> some View {
        content
            .alert(viewModel.alert?.title ?? "", isPresented: Binding(
                get: { viewModel.alert != nil }, set: { if !$0 { viewModel.alert = nil } }
            )) {
                Button("OK", role: .cancel) {}
            } message: {
                Text(viewModel.alert?.message ?? "")
            }
            .alert("Rename thread", isPresented: Binding(
                get: { viewModel.renameTarget != nil }, set: { if !$0 { viewModel.renameTarget = nil } }
            )) {
                TextField("Rename thread", text: $viewModel.renameText)
                Button("Cancel", role: .cancel) {}
                Button("Rename") { Task { await viewModel.commitRename(client: client, refresh: refresh) } }
            }
            .confirmationDialog("Delete thread?", isPresented: Binding(
                get: { viewModel.deleteTarget != nil }, set: { if !$0 { viewModel.deleteTarget = nil } }
            ), titleVisibility: .visible) {
                Button("Delete", role: .destructive) { Task { await viewModel.confirmDelete(client: client, refresh: refresh) } }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text(viewModel.deleteTarget.map { viewModel.deletionMessage(for: $0) } ?? "")
            }
            .sheet(item: $viewModel.customSnoozeTarget) { thread in
                ThreadsCustomSnoozeSheet(
                    onClose: { viewModel.customSnoozeTarget = nil },
                    onSnooze: { until in
                        viewModel.customSnoozeTarget = nil
                        Task { await viewModel.snooze(thread, until: until, client: client, refresh: refresh) }
                    }
                )
                .environment(\.goatPalette, palette)
            }
    }
}
