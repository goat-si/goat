import SwiftUI

/// M4-C Machines & Connections surface showing multi-host routes, latency, online indicators,
/// Select / Set Home / Reconnect / Forget confirmation, and Recently Forgotten re-add recovery.
public struct MachinesScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: MachinesViewModel
    public let onNavigateBack: (() -> Void)?
    public let onPairNewMachine: (() -> Void)?

    public init(
        viewModel: MachinesViewModel,
        onNavigateBack: (() -> Void)? = nil,
        onPairNewMachine: (() -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onNavigateBack = onNavigateBack
        self.onPairNewMachine = onPairNewMachine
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
        .confirmationDialog(
            viewModel.pendingConfirmation?.title ?? "",
            isPresented: Binding(
                get: { viewModel.pendingConfirmation != nil },
                set: { if !$0 { viewModel.cancelConfirmation() } }
            ),
            titleVisibility: .visible
        ) {
            if let pending = viewModel.pendingConfirmation {
                Button(pending.confirmButtonTitle, role: .destructive) {
                    let confirmed = pending
                    viewModel.cancelConfirmation()
                    Task { await viewModel.confirmForgetMachine(confirmed) }
                }
                Button("Cancel", role: .cancel) {
                    viewModel.cancelConfirmation()
                }
            }
        } message: {
            Text(viewModel.pendingConfirmation?.message ?? "")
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
            Text("Machines & Connections")
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)
            Spacer()
            if let onPairNewMachine {
                Button(action: onPairNewMachine) {
                    Image(systemName: "plus")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Pair machine")
            }
            Button {
                Task { await viewModel.load() }
            } label: {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Refresh machines")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Checking host routes & latencies", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load machines",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded(let snapshot):
            VStack(spacing: 0) {
                filterBar(snapshot: snapshot)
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

                        if viewModel.filteredHosts.isEmpty {
                            GoatEmptyStateView(
                                symbolName: "desktopcomputer",
                                title: snapshot.hosts.isEmpty ? "No machines connected" : "No matching machines",
                                subtitle: snapshot.hosts.isEmpty
                                    ? "Pair a host or re-add a recently forgotten machine to get started."
                                    : "Clear the search query or route filter to view all paired machines.",
                                actionTitle: snapshot.hosts.isEmpty ? nil : "Reset filters",
                                onAction: snapshot.hosts.isEmpty ? nil : { viewModel.resetFilters() }
                            )
                        } else {
                            ForEach(viewModel.filteredHosts) { host in
                                MachineHostCardView(
                                    host: host,
                                    isBusy: viewModel.busyHostID == host.id,
                                    onSelect: { Task { await viewModel.selectMachine(id: host.id) } },
                                    onSetHome: { Task { await viewModel.setHomeMachine(id: host.id) } },
                                    onReconnect: { Task { await viewModel.reconnectMachine(id: host.id) } },
                                    onForget: { viewModel.requestForgetConfirmation(host: host) }
                                )
                            }
                        }

                        if !snapshot.forgottenHosts.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                Text("Recently forgotten")
                                    .font(GoatTokens.Typography.sectionTitle)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                ForEach(snapshot.forgottenHosts) { host in
                                    ForgottenMachineRowView(
                                        host: host,
                                        isBusy: viewModel.busyHostID == host.id,
                                        onReAdd: { Task { await viewModel.reAddMachine(id: host.id) } }
                                    )
                                }
                            }
                            .padding(.top, 4)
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

    private func filterBar(snapshot: MachinesSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            GoatSearchField("Search host name, IP, or route", text: $viewModel.searchQuery)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(MachinesFilterOption.allCases) { option in
                        let count: Int? = option == .all
                            ? snapshot.hosts.count
                            : (option == .online ? snapshot.onlineCount : nil)
                        GoatFilterChip(option.rawValue, count: count, isSelected: viewModel.filter == option) {
                            viewModel.filter = option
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
            Text("Device offline — showing last known host routes.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
            Spacer()
        }
        .padding(12)
        .goatCardStyle(palette)
    }
}
