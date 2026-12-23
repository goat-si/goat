import SwiftUI

/// The Threads tab: RN `ThreadsTabHeader` + `PhoneThreadsHome` + `HomeThreadList` (`HomeScreen.tsx:233-1113`).
public struct ThreadsTabView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.workspaceTabActive) private var isTabActive
    @Environment(\.scenePhase) private var scenePhase
    @Bindable public var workspace: WorkspaceViewModel
    private let destinationsOverride: ThreadsTabDestinations?
    @State private var viewModel: ThreadsViewModel
    @State private var scrollOffset = ThreadsScrollOffsetHandle()
    @State private var scrollTarget: CGFloat?
    @State private var draftToDiscard: NewTaskPendingDraft?
    @State private var syncStatus = ThreadsSyncStatusModel()

    public init(workspace: WorkspaceViewModel, destinations: ThreadsTabDestinations? = nil) {
        self.workspace = workspace
        self.destinationsOverride = destinations
        self._viewModel = State(initialValue: Self.makeViewModel(for: workspace))
    }

    /// The tab's view model, attached to the shared Machines sheet pick before its first host fetch (a cold start
    /// with a persisted pick must not read the stale list preference first).
    static func makeViewModel(for workspace: WorkspaceViewModel) -> ThreadsViewModel {
        let viewModel = ThreadsViewModel()
        viewModel.fleetUI = workspace.fleetUI
        return viewModel
    }

    /// Starts on a prepared view model (previews and snapshot evidence of states reached by gestures).
    init(workspace: WorkspaceViewModel, destinations: ThreadsTabDestinations? = nil, viewModel: ThreadsViewModel) {
        self.workspace = workspace
        self.destinationsOverride = destinations
        self._viewModel = State(initialValue: viewModel)
    }

    private var destinations: ThreadsTabDestinations {
        destinationsOverride ?? .workspaceDefaults(workspace, viewModel: viewModel)
    }

    private var threads: [ThreadSummary] {
        viewModel.listedThreads(
            workspaceThreads: workspace.loadPhase == .loaded ? workspace.threads : nil,
            selectedThreadID: workspace.selectedThreadID
        )
    }
    private var machines: [MachineSummary] { workspace.machines }
    /// RN: enabled and connected environments (`ThreadsTerminalsView.tsx:30-40`).
    var connectedMachineIDs: Set<String> { Set(machines.filter { $0.status.countsAsOnline }.map(\.id)) }

    /// RN's Unsent drafts, under the list's machine, project (including PR #6936 unified repo grouping) and search filters.
    private func pendingDrafts(projectOptions: [ThreadProjectOption]) -> [NewTaskPendingDraft] {
        let projectScope = viewModel.showsTerminals
            ? nil
            : viewModel.scopedProjectKey(in: projectOptions)
        return Self.filteredPendingDrafts(
            workspace.pendingNewTaskDrafts?.drafts ?? [],
            machineID: viewModel.selectedMachineID,
            scopedProjectKey: projectScope,
            searchQuery: viewModel.isSearchPresented ? viewModel.searchQuery : "",
            catalog: viewModel.projectRepositoryCatalog
        )
    }

    static func filteredPendingDrafts(
        _ drafts: [NewTaskPendingDraft],
        machineID: String?,
        scopedProjectKey: String?,
        searchQuery: String,
        catalog: ThreadProjectRepositoryCatalog = .empty
    ) -> [NewTaskPendingDraft] {
        catalog.filteredPendingDrafts(
            drafts,
            machineID: machineID,
            scopedProjectKey: scopedProjectKey,
            searchQuery: searchQuery
        )
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    static func isEffectivelyActive(isTabActive: Bool, scenePhase: ScenePhase) -> Bool {
        isTabActive && scenePhase != .background
    }

    private func resolveRenderSnapshot(active: Bool) -> ThreadsViewModel.ActiveRenderSnapshot {
        guard active else {
            return viewModel.resolveRenderSnapshot(
                active: false,
                workspaceThreads: nil,
                machines: [],
                bots: [],
                selectedThreadID: nil
            )
        }
        let liveBots = workspace.bots
        return viewModel.resolveRenderSnapshot(
            active: true,
            workspaceThreads: workspace.loadPhase == .loaded ? workspace.threads : nil,
            machines: machines,
            bots: liveBots,
            selectedThreadID: workspace.selectedThreadID
        )
    }

    public var body: some View {
        let active = Self.isEffectivelyActive(isTabActive: isTabActive, scenePhase: scenePhase)
        let snapshot = resolveRenderSnapshot(active: active)
        let resolvedThreads = snapshot.threads
        let resolvedMachines = snapshot.machines
        let resolvedBots = snapshot.bots
        let botSessionIDs = snapshot.botSessionIDs
        let projectOptions = snapshot.projectOptions
        let layout = snapshot.layout
        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: viewModel.isSearchPresented ? "xmark" : "magnifyingglass",
                trailingAccessibilityLabel: viewModel.isSearchPresented
                    ? GoatL10n.string(.actionCancel, locale: effectiveLocale)
                    : GoatL10n.string(.threadsSearchPlaceholder, locale: effectiveLocale),
                onAccountTap: { workspace.presentAccountMenu() },
                onTrailingTap: toggleSearch
            ) {
                WorkspaceCompactBrandTitle(
                    connectionSubtitle: quietConnectionSubtitle,
                    isDegraded: workspace.connectionIsDegraded,
                    penChannel: workspace.identity.penChannel,
                    onStatusTap: workspace.openEnvironmentSettingsAction
                )
            }
            if viewModel.isSearchPresented {
                ThreadsSearchField(text: $viewModel.searchQuery)
                if !viewModel.pager.isPending, let reader = workspace.client as? any ThreadSearchGapsReading {
                    HistorySearchUnavailableHostsView(hosts: reader.searchUnavailableHosts(query: viewModel.searchQuery))
                        .padding(.horizontal, 16)
                }
            }
            ThreadsOfflineHubBannerHost(workspace: workspace, machines: resolvedMachines) { viewModel.fleetUI?.select($0) }
            filterRow(machines: resolvedMachines, projectOptions: projectOptions)
            if viewModel.showsTerminalsRoster(terminalRouteAvailable: destinations.openTerminal != nil) {
                terminals(resolvedThreads: resolvedThreads, resolvedMachines: resolvedMachines, isTabActive: active)
            } else {
                list(
                    layout,
                    resolvedThreads: resolvedThreads,
                    resolvedMachines: resolvedMachines,
                    resolvedBots: resolvedBots,
                    projectOptions: projectOptions,
                    botSessionIDs: botSessionIDs,
                    isTabActive: active
                )
            }
        }
        .background(RNWorkspaceSurfaces.listCanvas(for: palette).color.ignoresSafeArea())
        .overlay(alignment: .bottom) { undoToast }
        .modifier(ThreadsSyncStatusObserver(model: syncStatus, workspace: workspace))
        .modifier(ThreadsDialogs(viewModel: viewModel, client: workspace.client, refresh: refreshAll))
        .modifier(ThreadsOrganizeMount(viewModel: viewModel, workspace: workspace, threads: resolvedThreads, refresh: refreshAll))
        .modifier(ThreadBotsFoldObserver(viewModel: viewModel, running: layout.runningBotThreads.map(\.id)))
        .modifier(ThreadsLiveObservers(
            viewModel: viewModel,
            workspace: workspace,
            isTabActive: active,
            layout: layout,
            threads: resolvedThreads,
            machines: resolvedMachines,
            destinations: destinations,
            terminalsRefreshKey: active ? terminalsRefreshKey : "inactive",
            pendingMachineStatusKey: active ? pendingMachineStatusKey : "inactive",
            pendingMissingBranchKey: active ? pendingMissingBranchKey : "inactive",
            hostFetch: hostFetch
        ))
        .alert(draftToDiscard?.destructiveAlertTitle ?? "Discard draft?", isPresented: Binding(
            get: { draftToDiscard != nil }, set: { if !$0 { draftToDiscard = nil } }
        ), presenting: draftToDiscard) { draft in
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
            Button(draft.destructiveActionLabel ?? "Discard", role: .destructive) {
                Task {
                    if let error = await workspace.pendingNewTaskDrafts?.remove(draft) {
                        viewModel.alert = ThreadsAlert(
                            title: draft.canDelete ? "Could not delete pending task" : "Could not discard draft",
                            message: error
                        )
                    }
                }
            }
        } message: { draft in
            Text(draft.destructiveAlertMessage ?? "“\(draft.title)” will be removed.")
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

    private func filterRow(machines: [MachineSummary], projectOptions: [ThreadProjectOption]) -> some View {
        let selectedName = viewModel.selectedMachineID.map { id in machines.first { $0.id == id }?.name ?? id }
        let terminalRoute = destinations.openTerminal != nil
        let onlineIDs = Set(machines.filter { $0.status.countsAsOnline }.map(\.id))
        return ThreadsFilterRow(
            machines: machines,
            selectedMachineName: selectedName,
            needsYouCount: workspace.needsYouCount,
            terminalsCount: viewModel.terminalsLoaded
                ? ThreadsTerminalsModel.chipCount(viewModel.scopedTerminalSessions(connectedMachineIDs: onlineIDs)) : nil,
            showsTerminalsChip: viewModel.showsTerminalsChip(terminalRouteAvailable: terminalRoute),
            terminalsSelected: viewModel.showsTerminalsRoster(terminalRouteAvailable: terminalRoute),
            projects: projectOptions,
            // RN marks the chip selected only for a listed project (`ThreadListFilters.tsx:320-322,405`).
            selectedProject: viewModel.scopedProjectKey(in: projectOptions),
            selectedProjectLabel: viewModel.selectedProjectLabel(in: projectOptions),
            showsReset: viewModel.showsResetFilters,
            onMachines: destinations.openMachines,
            onToggleTerminals: { viewModel.toggleTerminals() },
            onSelectProject: { viewModel.selectProject($0) },
            onReset: { viewModel.resetFilters() }
        )
    }

    private func terminals(
        resolvedThreads: [ThreadSummary],
        resolvedMachines: [MachineSummary],
        isTabActive: Bool
    ) -> some View {
        let connected = resolvedMachines.filter { machine in
            machine.status.countsAsOnline && (viewModel.selectedMachineID == nil || viewModel.selectedMachineID == machine.id)
        }
        let onlineIDs = Set(resolvedMachines.filter { $0.status.countsAsOnline }.map(\.id))
        let allThreads = isTabActive ? (workspace.threads + resolvedThreads) : resolvedThreads
        var titles: [String: String] = [:]
        titles.reserveCapacity(allThreads.count * 2)
        for thread in allThreads {
            if titles[thread.id] == nil {
                titles[thread.id] = thread.title
            }
            let raw = HostScopedThreadID.rawThreadID(from: thread.id)
            if titles[raw] == nil {
                titles[raw] = thread.title
            }
        }
        return ThreadsTerminalsView(
            sessions: viewModel.scopedTerminalSessions(connectedMachineIDs: onlineIDs),
            machines: connected,
            threadTitles: titles,
            closes: viewModel.terminalCloses,
            client: workspace.client,
            onNewTerminal: destinations.newTerminal,
            onOpenTerminal: destinations.openTerminal
        )
        .refreshable { await viewModel.loadTerminals(client: workspace.client) }
    }

    // MARK: List

    @ViewBuilder
    private func list(
        _ layout: ThreadListLayout,
        resolvedThreads: [ThreadSummary],
        resolvedMachines: [MachineSummary],
        resolvedBots: [BotRosterItem],
        projectOptions: [ThreadProjectOption],
        botSessionIDs: Set<String>,
        isTabActive: Bool
    ) -> some View {
        let allPending = workspace.pendingNewTaskDrafts?.drafts ?? []
        let pending = pendingDrafts(projectOptions: projectOptions)
        if workspace.loadPhase == .loaded,
           Self.showsList(
               hasThreads: viewModel.hasAnyThreads(
                   layout: layout,
                   threads: isTabActive ? workspace.threads : resolvedThreads,
                   knownBotSessionThreadIDs: botSessionIDs
               ),
               hasPending: !allPending.isEmpty,
               pendingError: workspace.pendingNewTaskDrafts?.pendingCreationsError
           ) {
                let displayItems = ThreadsListDisplayItems.build(
                    items: layout.items, pending: pending, pendingError: workspace.pendingNewTaskDrafts?.pendingCreationsError
                )
                let dividedRows = ThreadsListDisplayItems.dividedRowIDs(displayItems)
                let known = Self.knownThreads(live: workspace.threads, listed: resolvedThreads, isTabActive: isTabActive)
                let botThreads = viewModel.botsFoldThreads(layout, threads: known)
                List {
                    // RN DecisionInboxRow heads the split-view thread sidebar (ThreadNavigationSidebar.tsx:775).
                    if Self.showsDecisionsRow(usesColumns: workspace.navigator.usesColumns) {
                        DecisionInboxRow(workspace: workspace)
                            .listRowInsets(EdgeInsets())
                            .listRowSeparator(.hidden)
                            .listRowBackground(Color.clear)
                    }
                    // RN `ThreadListBotsFold` (`HomeScreen.tsx:886,943,1011`): collapsible `> Bots · N running`
                    // row cleanly separated above Priority.
                    if !botThreads.isEmpty {
                        ThreadListBotsFoldView(
                            running: botThreads,
                            allThreads: known,
                            bots: resolvedBots,
                            showsMachineLabel: resolvedMachines.count > 1,
                            isExpanded: $viewModel.isBotsFoldExpanded,
                            onSelectThread: { open($0) }
                        )
                        .environment(\.botFacesComeFromComputers, !(workspace.client is PreviewGoatCoreClient))
                        .listRowInsets(EdgeInsets())
                        .listRowSeparator(.hidden)
                        .listRowBackground(RNWorkspaceSurfaces.listCanvas(for: palette).color)
                    }
                    ThreadsGroupsMountHostView(viewModel: viewModel, workspace: workspace, threads: resolvedThreads, onOpenThread: { open($0) })
                        .listRowInsets(EdgeInsets()).listRowSeparator(.hidden).listRowBackground(RNWorkspaceSurfaces.listCanvas(for: palette).color)
                    ForEach(displayItems) { item in
                        displayItemView(item, dividedRows: dividedRows, resolvedThreads: resolvedThreads, resolvedMachines: resolvedMachines)
                            .listRowInsets(EdgeInsets())
                            .listRowSeparator(.hidden)
                            .listRowBackground(RNWorkspaceSurfaces.listCanvas(for: palette).color)
                    }
                    if displayItems.isEmpty, let empty = listEmpty(resolvedMachines: resolvedMachines, projectOptions: projectOptions) {
                        ThreadsMessageView(
                            title: empty.title,
                            detail: empty.detail,
                            actionTitle: empty.offersNewThread && destinations.newThread != nil
                                ? GoatL10n.string(.actionNewThread, locale: effectiveLocale)
                                : nil,
                            onAction: destinations.newThread
                        )
                            .listRowSeparator(.hidden)
                            .listRowBackground(RNWorkspaceSurfaces.listCanvas(for: palette).color)
                    }
                    if let paging = viewModel.paging(layout: layout) {
                        ThreadListPagingRow(paging: paging, onMore: { viewModel.showMore() },
                                            onLess: { viewModel.showLess() })
                            .listRowInsets(EdgeInsets())
                            .listRowSeparator(.hidden)
                            .listRowBackground(RNWorkspaceSurfaces.listCanvas(for: palette).color)
                    }
                }
                .threadsScrollOffset(scrollOffset)
                .listStyle(.plain)
                .scrollContentBackground(.hidden)
                .scrollIndicators(.hidden)
                .scrollDismissesKeyboard(.interactively)
                .refreshable {
                    // RN fires a light impact as the pull starts (`use-environment-pull-refresh.ts:38-41`).
                    viewModel.effects.lightImpact()
                    await workspace.recoverConnections()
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
            // RN keeps the row above an empty sidebar list too (ThreadNavigationSidebar.tsx:840, 854).
            let empty = VStack(spacing: 0) {
                if Self.showsDecisionsRow(usesColumns: workspace.navigator.usesColumns) {
                    DecisionInboxRow(workspace: workspace)
                }
                ThreadsGroupsMountHostView(viewModel: viewModel, workspace: workspace, threads: resolvedThreads, onOpenThread: { open($0) })
                emptyState
            }
            ViewThatFits(in: .vertical) { empty; ScrollView { empty } }
        }
    }

    /// The Decisions row heads the thread list in split view only (RN sidebar); it hides itself with nothing pending.
    static func showsDecisionsRow(usesColumns: Bool) -> Bool { usesColumns }

    /// Every thread the phone knows, for the bots fold. A hidden tab keeps its frozen list.
    static func knownThreads(live: [ThreadSummary], listed: [ThreadSummary], isTabActive: Bool) -> [ThreadSummary] {
        isTabActive && !live.isEmpty ? live : listed
    }

    /// Whether the list (and not the empty state) is drawn.
    static func showsList(hasThreads: Bool, hasPending: Bool, pendingError: String?) -> Bool {
        // A failed pending listing keeps the list so its error and Retry are shown (P18B-03).
        hasThreads || hasPending || pendingError != nil
    }

    /// RN `showTrailingDivider` (`threadListV2ListItems.ts:396-404`): divider between consecutive pending rows and
    /// before a following thread row, never before a section/shelf header or at the end of the list.
    static func pendingTrailingDivider(at index: Int, count: Int, nextItem: ThreadListItem?) -> Bool {
        if index + 1 < count { return true }
        if case .row? = nextItem { return true }
        return false
    }

    /// Where RN puts the Unsent rows (`threadListV2ListItems.ts:360-364`): after Priority and the Threads label, before
    /// the active rows and shelves. With Priority rows but no Threads label yet, RN adds that label above them.
    static func pendingInsertion(in items: [ThreadListItem], hasPending: Bool) -> (index: Int, addsThreadsLabel: Bool) {
        if let divider = items.firstIndex(of: .threadsDivider) { return (divider + 1, false) }
        guard case .priorityHeader? = items.first else { return (0, false) }
        let end = items.firstIndex { if case .shelfHeader = $0 { return true } else { return false } } ?? items.endIndex
        return (end, hasPending)
    }

    @ViewBuilder
    private func displayItemView(
        _ item: ThreadsListDisplayItem,
        dividedRows: Set<String>,
        resolvedThreads: [ThreadSummary],
        resolvedMachines: [MachineSummary]
    ) -> some View {
        switch item {
        case .priorityHeader(let count):
            ThreadListPriorityHeader(
                count: count,
                canMarkAllRead: viewModel.canMarkAllRead(threads: resolvedThreads),
                canClearRead: viewModel.canClearRead(threads: resolvedThreads),
                onMarkAllRead: {
                    Task { await viewModel.markAllRead(threads: resolvedThreads, client: workspace.client, refresh: refreshAll) }
                },
                onClearRead: {
                    Task { await viewModel.clearReadThreads(threads: resolvedThreads, client: workspace.client, refresh: refreshAll) }
                }
            )
        case .threadsDivider:
            ThreadListSectionLabel(label: GoatL10n.string(.threadsTitle, locale: effectiveLocale))
        case .unsentHeader:
            ThreadListSectionLabel(label: "Unsent")
        case .pendingLoadError(let message):
            ThreadPendingLoadErrorRow(message: message) {
                Task { await workspace.pendingNewTaskDrafts?.retryPendingCreations() }
            }
        case .pending(let draft, let showTrailingDivider):
            let pendingList = workspace.pendingNewTaskDrafts
            let machineLabel = resolvedMachines.count > 1 ? resolvedMachines.first { $0.id == draft.environmentId }?.name : nil
            ThreadPendingDraftRow(
                draft: draft,
                hasProject: pendingList?.hasProject(for: draft) ?? false,
                projectTitle: pendingList?.projectTitle(for: draft),
                fallbackBranch: pendingList?.resolvedBranch(for: draft),
                machineLabel: machineLabel,
                machineKind: pendingList?.environmentKind(for: draft),
                showTrailingDivider: showTrailingDivider,
                onOpen: { pendingList?.open(draft) },
                onDiscard: { draftToDiscard = draft },
                onRetryUpload: draft.canRetryUpload ? {
                    Task {
                        if let error = await pendingList?.retryUpload(draft) {
                            viewModel.alert = ThreadsAlert(title: "Upload failed", message: error)
                        }
                    }
                } : nil
            )
        case .shelfHeader(let shelf, let count, let expanded):
            ThreadListShelfHeader(shelf: shelf, count: count, expanded: expanded) { viewModel.toggleShelf(shelf) }
        case .row(let row):
            rowView(row, showsMachineLabel: resolvedMachines.count > 1, divided: dividedRows.contains(row.id))
        case .launchGroup(let group):
            ThreadLaunchGroupRowView(
                label: group.summary.localizedDisplayText(locale: effectiveLocale),
                states: group.summary.dots,
                depth: group.depth,
                expanded: group.expanded,
                onToggle: {
                    withAnimation(.snappy(duration: 0.2)) {
                        viewModel.toggleLaunchGroup(
                            parentID: group.parentID,
                            machineID: group.machineID,
                            isExpanded: group.expanded,
                            onRoute: group.onRoute,
                            selectedThreadID: workspace.selectedThreadID,
                            loadedCount: group.loadedCount,
                            summaryCount: group.summary.count,
                            client: workspace.client
                        )
                    }
                }
            )
        case .launchMore(let parentID, let machineID, let depth, let hidden, let loadedCount):
            ThreadLaunchMoreRowView(hidden: hidden, depth: depth) {
                viewModel.showMoreLaunchChildren(
                    parentID: parentID,
                    machineID: machineID,
                    loadedCount: loadedCount,
                    client: workspace.client
                )
            }
        case .launchStatus(let parentID, let machineID, let depth, let state):
            ThreadLaunchGroupStatusRowView(depth: depth, state: state) {
                viewModel.loadLaunchPage(parentID: parentID, machineID: machineID, client: workspace.client)
            }
        }
    }

    private func rowView(_ row: ThreadListRowModel, showsMachineLabel: Bool, divided: Bool) -> some View {
        let context = viewModel.rowActionContext(for: row, destinations: destinations, client: workspace.client)
        // OPT-19 P2: expanded launch children (`depth > 0`) derive snoozeWakeLabel inside `ThreadRowView`
        // under their own visibility-gated minute clock so offscreen rows skip minute-tick re-renders.
        let wake = row.depth == 0
            ? row.lifecycle.snoozedUntil.map { snoozeWakeLabel(until: $0, now: Date(), calendar: .current) }
            : nil
        return ThreadRowView(
            row: row,
            swipe: ThreadRowActionResolver.swipe(context),
            menu: ThreadRowActionResolver.menu(context),
            showsPreview: viewModel.isSearchPresented && !viewModel.searchQuery.isEmpty,
            snoozeWakeLabel: wake,
            pullRequest: ThreadRowPullRequest.resolve(for: row.thread, links: viewModel.linkedPullRequests[row.thread.id] ?? [],
                                                      canOpen: destinations.canOpenRoute),
            onOpenPullRequest: destinations.openRoute,
            showsMachineLabel: showsMachineLabel,
            canDismissWoke: context.canDismissWoke,
            isSelected: workspace.navigator.usesColumns && workspace.selectedThreadID == row.thread.id,
            showsTrailingDivider: divided && !workspace.navigator.usesColumns,
            onOpen: { open(row.thread) },
            onAction: { action in
                Task {
                    await viewModel.perform(action, on: row, client: workspace.client,
                                            destinations: destinations, refresh: refreshAll)
                }
            }
        )
        .equatable()
    }

    func open(_ thread: ThreadSummary) {
        viewModel.openThread(thread, in: workspace)
        // RN cancels search once the thread covers the list on a phone (`HomeRouteScreen.tsx:120-132`).
        if let anchor = viewModel.threadWillOpen(stackedLayout: horizontalSizeClass != .regular) {
            scrollTarget = anchor
        }
    }

    private func listEmpty(resolvedMachines: [MachineSummary], projectOptions: [ThreadProjectOption]) -> ThreadsListEmptyState? {
        let machineLabel = viewModel.selectedMachineID.map { id in resolvedMachines.first { $0.id == id }?.name ?? "this environment" }
        // The host search page is RN's paging; native has no separate message search, so "Search failed" (RN
        // `threadSearch.failed`) has no source until the host reports message matches apart from titles.
        return ThreadsListEmptyState.derive(
            query: viewModel.isSearchPresented ? viewModel.searchQuery : "",
            pagingFailed: viewModel.searchFailed,
            searchPending: viewModel.isSearchPending,
            searchFailed: viewModel.searchFailed,
            projectTitle: viewModel.selectedProjectLabel(in: projectOptions),
            machineLabel: machineLabel,
            locale: effectiveLocale
        )
    }

    @ViewBuilder
    private var emptyState: some View {
        let state = workspace.protocolMismatch.map { ThreadsEmptyState.mismatch(computer: $0.computer, side: $0.side, locale: effectiveLocale) } ?? .derive(loadState: workspace.loadState, locale: effectiveLocale)
        if state.showsSkeleton {
            GoatLoadingSkeletonView(label: state.title, rowCount: 6)
        } else {
            ThreadsMessageView(title: state.title, detail: state.detail,
                               actionTitle: emptyAction(state) == nil ? nil : state.localizedActionTitle(locale: effectiveLocale),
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

    /// The host page source (RN `queryRustShellThreadPage`): `searchThreads` on the workspace client.
    private var hostFetch: ThreadListPager.Fetch {
        let client = workspace.client
        return { query in try await client.searchThreads(query: query) }
    }

    private func refreshAll() async {
        await workspace.refresh()
        await workspace.pendingNewTaskDrafts?.refreshSubmissionStates()
        await viewModel.loadPage(fetch: hostFetch)
        await viewModel.refreshRowData(threads: threads, client: workspace.client)
        await viewModel.loadTerminals(client: workspace.client)
    }

    /// Re-runs terminal roster loading when machines come online, when returning from a Terminal/sheet,
    /// or when live terminal events (`terminal_open`, `terminal_status`, `terminal_exited`, `terminal_close`) arrive.
    private var terminalsRefreshKey: String {
        let hasThreads = !workspace.threads.isEmpty
        return "\(connectedMachineIDs.sorted().joined(separator: ","))|\(hasThreads)|\(viewModel.rowDataToken)|\(viewModel.terminalsRevision)"
    }

    /// Refreshes outbox-backed creations when machine connectivity changes; outbox, workspace, and draft live-state
    /// changes drive `NewTaskPendingDraftList` directly (never gated on visible/filtered row IDs).
    private var pendingMachineStatusKey: String {
        machines.map { "\($0.id):\($0.status.rawValue)" }.joined(separator: ",")
    }

    /// Loads default/current fallback branches only when draft rows without a stored branch appear.
    private var pendingMissingBranchKey: String {
        (workspace.pendingNewTaskDrafts?.drafts ?? [])
            .filter { !$0.isPendingCreation && ($0.branch ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
            .map(\.draftId)
            .joined(separator: ",")
    }

    /// Quiet connection subtitle shown only when connectivity is not healthy (`PHIL-02`).
    var quietConnectionSubtitle: String? {
        guard workspace.loadPhase == .loaded else { return nil }
        return workspace.protocolMismatch.map { $0.side.title(computer: $0.computer, locale: effectiveLocale) } ?? ThreadsConnectionStatus.subtitle(active: workspace.activeMachine, isSyncing: syncStatus.isSyncing)
    }
}

/// Rename prompt, delete confirmation, failure alerts and the custom snooze sheet (`useThreadListActions.ts`).
private struct ThreadsLiveObservers: ViewModifier {
    let viewModel: ThreadsViewModel
    let workspace: WorkspaceViewModel
    let isTabActive: Bool
    let layout: ThreadListLayout
    let threads: [ThreadSummary]
    let machines: [MachineSummary]
    let destinations: ThreadsTabDestinations
    let terminalsRefreshKey: String
    let pendingMachineStatusKey: String
    let pendingMissingBranchKey: String
    let hostFetch: ThreadListPager.Fetch

    func body(content: Content) -> some View {
        let withWorkspaceSignals = content
            .onChange(of: isTabActive, initial: true) { _, active in
                viewModel.setTabActive(active)
            }
            .onChange(of: layout.priorityThreadIDs) { _, ids in viewModel.notePriorityRows(ids) }
            .onChange(of: layout.launchRevealParentIDs, initial: true) { _, ids in
                if !ids.isEmpty { viewModel.revealLaunchGroups(ids) }
            }
            .onChange(of: viewModel.launchGroupInitialReadKey(active: isTabActive, layout: layout), initial: true) { _, key in
                if !key.isEmpty && key != "inactive" {
                    viewModel.triggerPendingLaunchGroupInitialReads(visible: isTabActive, layout: layout, client: workspace.client)
                }
            }
            .onChange(of: workspace.selectedThreadID) { _, selectedID in
                viewModel.noteSelectedThread(selectedID)
            }
            .onChange(
                of: isTabActive
                    ? viewModel.workspaceThreadsRevision(for: workspace.loadPhase == .loaded ? workspace.threads : nil)
                    : 0,
                initial: true
            ) { _, _ in
                guard isTabActive else { return }
                let loaded = workspace.loadPhase == .loaded
                viewModel.noteWorkspaceThreads(loaded ? workspace.threads : nil)
            }
            .onChange(of: workspace.loadPhase) { _, nextPhase in
                guard isTabActive else { return }
                viewModel.noteWorkspaceThreads(nextPhase == .loaded ? workspace.threads : nil)
            }
            .onChange(of: viewModel.pager.isPending) { _, pending in
                if !pending { viewModel.notePriorityRows(layout.priorityThreadIDs) }
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                    .receive(on: DispatchQueue.main)
            ) { _ in
                viewModel.noteLiveWorkspaceSignal()
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveTerminalsDidChange)
                    .receive(on: DispatchQueue.main)
            ) { signal in
                viewModel.noteTerminalsChanged(signal)
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatVolatileCachesShouldTrim)
                    .receive(on: DispatchQueue.main)
            ) { _ in
                viewModel.trimVolatileCaches()
            }

        withWorkspaceSignals
            .task(id: destinations.openTerminal != nil) {
                // Without the ThreadTerminal route there is no roster, so a session's Terminals choice reads as All.
                if destinations.openTerminal == nil && viewModel.showsTerminals { viewModel.toggleTerminals() }
            }
            // The Machines sheet's shared selection is this tab's machine filter (lane S1b, home-list-options.ts:76-94).
            .onAppear { if viewModel.fleetUI !== workspace.fleetUI { viewModel.fleetUI = workspace.fleetUI } }
            .onChange(of: machines.map(\.id)) { _, ids in viewModel.invalidateForMachineChange(validMachineIDs: Set(ids)) }
            .task(id: isTabActive ? viewModel.rowDataKey(threads: threads) : "inactive") {
                guard isTabActive else { return }
                await viewModel.waitForBackTransitionSettleIfNeeded()
                guard !Task.isCancelled else { return }
                await viewModel.loadProjectRepositoryCatalog(client: workspace.client)
                await viewModel.loadLifecycle(threads: threads, client: workspace.client)
            }
            .task(id: isTabActive ? viewModel.pullRequestsDataKey(threads: threads) : "inactive") {
                guard isTabActive else { return }
                await viewModel.waitForBackTransitionSettleIfNeeded()
                guard !Task.isCancelled else { return }
                await viewModel.loadLinkedPullRequests(threads: threads, client: workspace.client)
            }
            .onChange(of: viewModel.pageWindowScope) { _, _ in viewModel.syncPageWindow() }
            .onChange(of: [workspace.navigator.presentations.count, workspace.navigator.path.count], initial: true) { _, depth in
                viewModel.noteNavigation(presentations: depth[0], pathDepth: depth[1])
            }
            .task(id: isTabActive ? viewModel.pageRequestKey : "inactive") {
                guard isTabActive else { return }
                await viewModel.loadPageIfNeeded(fetch: hostFetch)
            }
            .task(id: isTabActive ? viewModel.nextSnoozeWake(threads: threads) : nil) {
                // RN arms a timer for the earliest snooze so the row wakes on time (`HomeScreen.tsx:525-540`).
                guard isTabActive, let wake = viewModel.nextSnoozeWake(threads: threads) else { return }
                try? await Task.sleep(for: .seconds(max(0, wake.timeIntervalSinceNow) + 0.05))
                if !Task.isCancelled { viewModel.snoozeWakeReached() }
            }
            .task(id: isTabActive ? terminalsRefreshKey : "inactive") {
                guard isTabActive else { return }
                await viewModel.waitForBackTransitionSettleIfNeeded()
                guard !Task.isCancelled else { return }
                await viewModel.loadTerminals(client: workspace.client)
            }
            .task(id: isTabActive ? pendingMachineStatusKey : "inactive") {
                guard isTabActive else { return }
                await viewModel.waitForBackTransitionSettleIfNeeded()
                guard !Task.isCancelled else { return }
                await workspace.pendingNewTaskDrafts?.refreshSubmissionStates()
                await workspace.pendingNewTaskDrafts?.loadMissingBranches()
            }
            .task(id: isTabActive ? pendingMissingBranchKey : "inactive") {
                guard isTabActive else { return }
                await viewModel.waitForBackTransitionSettleIfNeeded()
                guard !Task.isCancelled else { return }
                await workspace.pendingNewTaskDrafts?.loadMissingBranches()
            }
    }
}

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
