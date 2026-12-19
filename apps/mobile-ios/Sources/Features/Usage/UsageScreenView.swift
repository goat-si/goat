import SwiftUI

/// Native iOS Usage Tokens & Cost screen (`PHIL-07` Data Before Lists).
///
/// Section order:
/// 1. Range selector (`7d` / `30d` / `All`) + single-line fleet status bar (shown even on empty ledger, RN #6339).
/// 2. Overview metric tiles (Total tokens, Estimated cost, Cache hit ratio, Active sessions).
/// 3. Daily Tokens & Cost monochrome bar chart with tactile scrub readout.
/// 4. Model breakdown summary (`By model`).
/// 5. `By machine` list strictly at the very bottom so large fleets never push summaries or charts off-screen.
public struct UsageScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: UsageViewModel
    public let onNavigateBack: (() -> Void)?
    public let onSelectMachine: ((UsageMachineBreakdownItem) -> Void)?

    public init(
        viewModel: UsageViewModel,
        onNavigateBack: (() -> Void)? = nil,
        onSelectMachine: ((UsageMachineBreakdownItem) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onNavigateBack = onNavigateBack
        self.onSelectMachine = onSelectMachine
    }

    public var body: some View {
        VStack(spacing: 0) {
            headerBar
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
            contentBody
        }
        .background(palette.screen.color)
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
        .onDisappear {
            viewModel.cancelPendingLoads()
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
            Text("Usage")
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)
            Spacer()
            if viewModel.isRefreshing {
                ProgressView()
                    .controlSize(.small)
                    .tint(palette.primary.color)
                    .accessibilityLabel("Refreshing usage")
            }
            Button {
                Task { await viewModel.retry() }
            } label: {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Refresh usage")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading usage metrics", rowCount: 4)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load usage",
                message: message,
                onRetry: { Task { await viewModel.retry() } }
            )
        case .loaded(let snapshot):
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    UsageRangeSelectorBar(
                        selectedRange: viewModel.selectedRange,
                        selectedMetric: viewModel.chartMetric,
                        onSelectRange: { range in
                            viewModel.selectRangeInBackground(range)
                        },
                        onSelectMetric: { metric in
                            viewModel.selectChartMetric(metric)
                        }
                    )

                    if viewModel.showsFleetStatusBar {
                        UsageFleetStatusBar(
                            status: viewModel.fleetStatus,
                            onRetry: viewModel.fleetStatus.isRetryable
                                ? { Task { await viewModel.retry() } }
                                : nil
                        )
                    }

                    ForEach(snapshot.visibleSections) { section in
                        sectionView(section, snapshot: snapshot)
                    }
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 16)
            }
            .refreshable {
                await viewModel.load()
            }
        }
    }

    @ViewBuilder
    private func sectionView(_ section: UsageSectionKind, snapshot: UsageSnapshot) -> some View {
        switch section {
        case .overview:
            VStack(alignment: .leading, spacing: 12) {
                UsageOverviewGrid(
                    overview: snapshot.overview,
                    isRefreshing: viewModel.isRefreshing
                )
                if snapshot.isLedgerEmpty {
                    UsageEmptyGuidanceCard(
                        range: snapshot.range,
                        onSelectAllRange: snapshot.range != .all
                            ? { viewModel.selectRangeInBackground(.all) }
                            : nil
                    )
                }
            }
        case .dailyChart:
            UsageDailyBarChartCard(
                daily: snapshot.daily,
                ratios: viewModel.normalizedDailyRatios,
                metric: viewModel.chartMetric,
                selectedIndex: viewModel.selectedDayIndex,
                onSelectIndex: { index in
                    viewModel.selectDailyBar(at: index)
                }
            )
        case .models:
            UsageModelBreakdownSection(
                models: viewModel.sortedModels,
                metric: viewModel.chartMetric,
                shareForModel: { item in
                    viewModel.modelShare(for: item)
                }
            )
        case .byMachine:
            UsageMachinesBreakdownSection(
                machines: viewModel.sortedMachines,
                omittedMachineCount: snapshot.omittedMachineCount,
                metric: viewModel.chartMetric,
                selectedMachineID: viewModel.selectedMachineID,
                onSelectMachine: { machine in
                    viewModel.selectMachine(id: machine.id)
                    onSelectMachine?(machine)
                }
            )
        }
    }
}
