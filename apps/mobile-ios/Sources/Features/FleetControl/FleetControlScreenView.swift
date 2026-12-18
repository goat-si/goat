import SwiftUI

/// M4-C Bot & Fleet Control surface displaying active bots, scheduled routines, Pause/Resume
/// controls, and the "Only my agents" fleet filter.
public struct FleetControlScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: FleetControlViewModel
    public let onNavigateBack: (() -> Void)?

    public init(
        viewModel: FleetControlViewModel,
        onNavigateBack: (() -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onNavigateBack = onNavigateBack
    }

    public var body: some View {
        VStack(spacing: 0) {
            headerBar
            Divider().overlay(palette.border.color)
            contentBody
        }
        .background(palette.screen.color)
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
    }

    private var headerBar: some View {
        HStack(spacing: 8) {
            if let onNavigateBack {
                Button(action: onNavigateBack) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
            }
            Text("Bot & Fleet Control")
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)
            Spacer()
            Button {
                Task { await viewModel.load() }
            } label: {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Refresh fleet")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading bots and scheduled runs", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load fleet status",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded(let snapshot):
            VStack(spacing: 0) {
                filterBar
                Divider().overlay(palette.border.color)

                ScrollView {
                    VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                        if snapshot.isOffline {
                            offlineBanner
                        }
                        if let error = viewModel.actionErrorMessage {
                            Text(error)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.danger.color)
                        } else if let banner = viewModel.statusBannerMessage {
                            Text(banner)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }

                        FleetSummaryMetricsCard(snapshot: snapshot)

                        if viewModel.filteredAgents.isEmpty && viewModel.filteredRoutines.isEmpty {
                            let hasActiveFilter = viewModel.onlyMyAgents
                                || viewModel.statusFilter != .all
                                || !viewModel.searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                            GoatEmptyStateView(
                                symbolName: "cpu",
                                title: hasActiveFilter ? "No matching agents or schedules" : "No agents or schedules configured",
                                subtitle: hasActiveFilter
                                    ? "Clear your search or \"Only my agents\" filter to inspect the full fleet."
                                    : "Connect a host or create a scheduled bot routine to manage fleet runs here.",
                                actionTitle: hasActiveFilter ? "Reset filters" : nil,
                                onAction: hasActiveFilter ? { viewModel.resetFilters() } : nil
                            )
                        } else {
                            if !viewModel.filteredAgents.isEmpty {
                                Text("Active Bots")
                                    .font(GoatTokens.Typography.sectionTitle)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                ForEach(viewModel.filteredAgents) { agent in
                                    FleetAgentCardView(
                                        agent: agent,
                                        isBusy: viewModel.busyItemID == agent.id,
                                        onTogglePause: {
                                            Task { await viewModel.toggleAgentPaused(agentID: agent.id) }
                                        }
                                    )
                                }
                            }

                            if !viewModel.filteredRoutines.isEmpty {
                                Text("Scheduled Runs")
                                    .font(GoatTokens.Typography.sectionTitle)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .padding(.top, 4)
                                ForEach(viewModel.filteredRoutines) { routine in
                                    FleetRoutineCardView(
                                        routine: routine,
                                        isBusy: viewModel.busyItemID == routine.id,
                                        onTogglePause: {
                                            Task { await viewModel.toggleRoutinePaused(routineID: routine.id) }
                                        },
                                        onTriggerNow: {
                                            Task { await viewModel.triggerRoutineNow(routineID: routine.id) }
                                        }
                                    )
                                }
                            }
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
                .refreshable {
                    await viewModel.load()
                }
            }
        }
    }

    private var filterBar: some View {
        VStack(alignment: .leading, spacing: 8) {
            GoatSearchField("Search bots, routines, or hosts", text: $viewModel.searchQuery)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    GoatFilterChip("Only my agents", isSelected: viewModel.onlyMyAgents) {
                        viewModel.toggleOnlyMyAgents()
                    }
                    ForEach(FleetStatusFilterOption.allCases) { option in
                        GoatFilterChip(option.rawValue, isSelected: viewModel.statusFilter == option) {
                            viewModel.statusFilter = option
                        }
                    }
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
    }

    private var offlineBanner: some View {
        HStack(spacing: 8) {
            Image(systemName: "wifi.slash")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(palette.warning.color)
            Text("Fleet telemetry is offline — showing last synced bot states.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
            Spacer()
        }
        .padding(12)
        .goatCardStyle(palette)
    }
}
