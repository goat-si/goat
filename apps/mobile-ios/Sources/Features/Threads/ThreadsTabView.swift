import SwiftUI

/// Exact 1:1 RN `HomeScreen` + `ThreadListFilters` + flat `ThreadListV2Row` rebuild for Native iOS.
public struct ThreadsTabView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var workspace: WorkspaceViewModel
    @State private var viewModel = ThreadsViewModel()

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
    }

    public var body: some View {
        let primaryAction = viewModel.resolvePrimaryHeaderAction(snapshot: workspace.snapshot)
        let machines = workspace.snapshot?.machines ?? []
        let projects = viewModel.availableProjects(from: workspace.snapshot?.threads ?? [])

        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: viewModel.isSearchPresented ? "xmark" : "magnifyingglass",
                trailingAccessibilityLabel: viewModel.isSearchPresented ? "Close thread search" : "Search threads",
                onAccountTap: { workspace.presentAccountMenu() },
                onTrailingTap: {
                    withAnimation(.snappy(duration: 0.2)) {
                        viewModel.toggleSearch()
                    }
                }
            ) {
                WorkspaceCompactBrandTitle(
                    connectionSubtitle: quietConnectionSubtitle,
                    isDegraded: workspace.connectionIsDegraded,
                    onStatusTap: workspace.openEnvironmentSettingsAction
                )
            }

            if viewModel.isSearchPresented {
                WorkspaceSearchField("Search threads", text: $viewModel.searchQuery, autoFocus: true)
            }

            ThreadsFilterBarView(
                viewModel: viewModel,
                machines: machines,
                projects: projects,
                needsYouCount: workspace.needsYouCount,
                onQueryChanged: {
                    Task { await viewModel.executeSearch(using: workspace.client) }
                }
            )

            if let actionError = viewModel.actionErrorMessage {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.circle")
                        .foregroundStyle(palette.danger.color)
                        .accessibilityHidden(true)
                    Text(actionError)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                    Spacer()
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 8)
            }

            content
        }
        .background(palette.screen.color)
        .sheet(
            isPresented: $viewModel.isNewThreadSheetPresented,
            onDismiss: { viewModel.cancelNewThreadCompose() }
        ) {
            NewThreadComposeSheetView(
                availableBots: workspace.snapshot?.bots ?? [],
                viewModel: viewModel
            ) {
                Task {
                    let expectedTab = workspace.selectedTab
                    let expectedMachineID = workspace.snapshot?.activeMachine?.id
                    let expectedThreadID = workspace.selectedThreadID
                    let expectedThreadMachineID = workspace.selectedThreadMachineID
                    if let created = await viewModel.submitNewThread(using: workspace.client) {
                        await workspace.refresh()
                        await viewModel.executeSearch(using: workspace.client)
                        workspace.openLaunchedThreadIfContextUnchanged(
                            created,
                            expectedTab: expectedTab,
                            expectedActiveMachineID: expectedMachineID,
                            expectedSelectedThreadID: expectedThreadID,
                            expectedSelectedThreadMachineID: expectedThreadMachineID
                        )
                    }
                }
            }
            .environment(\.goatPalette, palette)
        }
        .onChange(of: workspace.pendingThreadsComposeNonce) { _, _ in
            consumePendingComposeIfNeeded(primaryAction: primaryAction)
        }
        .onChange(of: viewModel.searchQuery) { _, _ in
            Task { await viewModel.executeSearch(using: workspace.client) }
        }
        .onChange(of: workspace.pendingThreadsFilterScope) { _, pendingScope in
            if let pendingScope {
                applyPendingScope(pendingScope)
            }
        }
        .onChange(of: workspace.snapshot?.machines.map(\.id) ?? []) { _, machineIDs in
            viewModel.invalidateForMachineChange(validMachineIDs: Set(machineIDs))
            Task { await viewModel.executeSearch(using: workspace.client) }
        }
        .onChange(of: workspace.snapshot?.activeMachine?.id) { _, _ in
            let valid = Set(workspace.snapshot?.machines.map(\.id) ?? [])
            viewModel.invalidateForMachineChange(validMachineIDs: valid)
            Task { await viewModel.executeSearch(using: workspace.client) }
        }
        .task {
            consumePendingComposeIfNeeded(primaryAction: primaryAction)
            if let pendingScope = workspace.pendingThreadsFilterScope {
                applyPendingScope(pendingScope)
            } else if case .loaded = workspace.loadState, !viewModel.hasSyncedRemoteSearch {
                await viewModel.executeSearch(using: workspace.client)
            }
        }
    }

    private func consumePendingComposeIfNeeded(primaryAction: ThreadsPrimaryHeaderAction) {
        guard workspace.consumePendingThreadsComposeRequest() else { return }
        switch primaryAction {
        case .composeNewThread(let defaultBot, _):
            viewModel.beginNewThreadCompose(defaultBot: defaultBot)
        case .pairMachine:
            workspace.presentPairing()
        }
    }

    /// Quiet connection subtitle shown ONLY when connectivity deviates from healthy (`PHIL-02` Default Is Silent).
    private var quietConnectionSubtitle: String? {
        guard case .loaded(let snapshot) = workspace.loadState else { return nil }
        guard let active = snapshot.activeMachine else { return "Not paired" }
        switch active.status {
        case .online:
            return nil
        case .connecting:
            return "Connecting…"
        case .degraded:
            return "\(active.name) · Degraded"
        case .offline:
            return "\(active.name) · Offline"
        case .authExpired:
            return "\(active.name) · Sign in required"
        }
    }

    private func applyPendingScope(_ scope: ThreadsFilterScope) {
        viewModel.filterScope = scope
        workspace.pendingThreadsFilterScope = nil
        Task { await viewModel.executeSearch(using: workspace.client) }
    }

    @ViewBuilder
    private var content: some View {
        switch workspace.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading threads", rowCount: 4)
        case .failed(let message):
            GoatErrorStateView(
                symbolName: "bolt.slash",
                title: "Threads unavailable",
                message: message,
                onRetry: { Task { await workspace.refresh() } },
                secondaryTitle: "Pair machine",
                onSecondary: { workspace.presentPairing() }
            )
        case .loaded(let snapshot):
            let resolved = viewModel.resolvedThreads(from: snapshot.threads)
            let canLoadMore = viewModel.hasMore || (!viewModel.hasSyncedRemoteSearch && snapshot.hasMoreThreads)
            let isSearching = !viewModel.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            if resolved.isEmpty && !canLoadMore {
                GoatEmptyStateView(
                    symbolName: viewModel.filterScope == .archived ? "archivebox" : "text.alignleft",
                    title: viewModel.filterScope == .archived ? "No archived threads" : "No matching threads",
                    subtitle: "Clear filters or pair a host to view active conversations.",
                    actionTitle: "Reset filters",
                    onAction: {
                        viewModel.clearAllFilters()
                        Task { await viewModel.executeSearch(using: workspace.client) }
                    }
                )
            } else {
                List {
                    if resolved.isEmpty {
                        Text("No matches on the first page. Load older threads to search further back.")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                            .padding(.vertical, 12)
                            .listRowInsets(flatRowInsets)
                            .listRowSeparator(.hidden)
                            .listRowBackground(Color.clear)
                    } else if viewModel.layoutMode == .grouped {
                        let groups = viewModel.groupedByProject(from: resolved)
                        ForEach(groups, id: \.project) { group in
                            ThreadListSectionHeader(
                                label: "\(group.project) (\(group.items.count))"
                            )
                            .listRowInsets(flatRowInsets)
                            .listRowSeparator(.hidden)
                            .listRowBackground(Color.clear)

                            ForEach(Array(group.items.enumerated()), id: \.element.id) { index, thread in
                                rowView(
                                    for: thread,
                                    showTrailingDivider: index < group.items.count - 1,
                                    isSearching: isSearching
                                )
                            }
                        }
                    } else {
                        ForEach(Array(resolved.enumerated()), id: \.element.id) { index, thread in
                            rowView(
                                for: thread,
                                showTrailingDivider: index < resolved.count - 1,
                                isSearching: isSearching
                            )
                        }
                    }

                    if canLoadMore {
                        HStack {
                            Spacer()
                            GoatSecondaryButton(
                                viewModel.isLoadingMore ? "Loading…" : "Load older threads",
                                systemImage: "arrow.down.circle",
                                isDisabled: viewModel.isLoadingMore
                            ) {
                                Task {
                                    if !viewModel.hasSyncedRemoteSearch {
                                        await viewModel.executeSearch(using: workspace.client)
                                    }
                                    await viewModel.loadMore(using: workspace.client)
                                }
                            }
                            Spacer()
                        }
                        .padding(.vertical, 12)
                        .listRowInsets(flatRowInsets)
                        .listRowSeparator(.hidden)
                        .listRowBackground(Color.clear)
                    }
                }
                .listStyle(.plain)
                .scrollContentBackground(.hidden)
                .scrollIndicators(.hidden)
                .background(palette.screen.color)
                .scrollDismissesKeyboard(.interactively)
                .refreshable {
                    await workspace.refresh()
                    await viewModel.executeSearch(using: workspace.client)
                }
            }
        }
    }

    private var flatRowInsets: EdgeInsets {
        EdgeInsets(top: 0, leading: 0, bottom: 0, trailing: 0)
    }

    private func rowView(
        for thread: ThreadSummary,
        showTrailingDivider: Bool,
        isSearching: Bool
    ) -> some View {
        ThreadRowCard(
            thread: thread,
            showTrailingDivider: showTrailingDivider,
            isSearching: isSearching,
            onOpen: { workspace.openThread(id: thread.id, machineID: thread.machineID) },
            onTogglePin: {
                Task {
                    _ = await viewModel.togglePin(thread: thread, using: workspace.client)
                    await workspace.refresh()
                }
            },
            onToggleArchive: {
                Task {
                    _ = await viewModel.toggleArchive(thread: thread, using: workspace.client)
                    await workspace.refresh()
                }
            }
        )
        .listRowInsets(flatRowInsets)
        .listRowSeparator(.hidden)
        .listRowBackground(Color.clear)
    }
}
