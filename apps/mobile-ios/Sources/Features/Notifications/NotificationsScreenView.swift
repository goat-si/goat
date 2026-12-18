import SwiftUI

/// M4-C Notifications inbox surface for approvals, mentions, read/unread & mute/unmute
/// reverse controls, and deep-link routing.
public struct NotificationsScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: NotificationsViewModel
    public let onNavigateBack: (() -> Void)?
    public let onOpenDeepLink: ((NotificationDeepLinkTarget) -> Void)?

    public init(
        viewModel: NotificationsViewModel,
        onNavigateBack: (() -> Void)? = nil,
        onOpenDeepLink: ((NotificationDeepLinkTarget) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onNavigateBack = onNavigateBack
        self.onOpenDeepLink = onOpenDeepLink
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
            Text("Notifications")
                .font(GoatTokens.Typography.headerTitle)
                .foregroundStyle(palette.foreground.color)
            Spacer()
            if (viewModel.snapshot?.unreadCount ?? 0) > 0 {
                GoatSecondaryButton("Mark All Read") {
                    Task { await viewModel.markAllRead() }
                }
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
            .accessibilityLabel("Refresh notifications")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading approvals and mentions", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load notifications",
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

                        if viewModel.filteredItems.isEmpty {
                            GoatEmptyStateView(
                                symbolName: viewModel.filter == .muted ? "bell.slash" : "bell",
                                title: viewModel.filter == .muted ? "No muted notifications" : "All caught up",
                                subtitle: viewModel.filter == .muted
                                    ? "Muted sources appear here so you can unmute them anytime."
                                    : "No notifications match this filter right now.",
                                actionTitle: viewModel.filter == .all && viewModel.searchQuery.isEmpty ? nil : "Reset filters",
                                onAction: viewModel.filter == .all && viewModel.searchQuery.isEmpty ? nil : { viewModel.resetFilters() }
                            )
                        } else {
                            ForEach(viewModel.filteredItems) { item in
                                NotificationInboxCardView(
                                    item: item,
                                    isBusy: viewModel.busyNotificationID == item.id,
                                    onOpen: {
                                        Task {
                                            if let target = await viewModel.openNotification(id: item.id) {
                                                onOpenDeepLink?(target)
                                            }
                                        }
                                    },
                                    onToggleRead: {
                                        Task { await viewModel.toggleRead(id: item.id) }
                                    },
                                    onToggleMute: {
                                        Task { await viewModel.toggleMuted(id: item.id) }
                                    }
                                )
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

    private func filterBar(snapshot: NotificationsSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            GoatSearchField("Search notifications or hosts", text: $viewModel.searchQuery)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(NotificationsFilterOption.allCases) { option in
                        let count: Int? = switch option {
                        case .unread: snapshot.unreadCount
                        case .muted: snapshot.mutedCount
                        default: nil
                        }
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
            Text("Offline — showing cached notifications; read/mute changes sync on reconnect.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
            Spacer()
        }
        .padding(12)
        .goatCardStyle(palette)
    }
}
