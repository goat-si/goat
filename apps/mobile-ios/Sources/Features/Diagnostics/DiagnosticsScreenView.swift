import SwiftUI

/// M4-C Diagnostics surface displaying redacted runtime/connection/cache health,
/// redacted copy/export actions, and confirmed volatile cache clearing.
public struct DiagnosticsScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: DiagnosticsViewModel
    public let onNavigateBack: (() -> Void)?
    public let onExportReady: ((RedactedDiagnosticsExport) -> Void)?

    public init(
        viewModel: DiagnosticsViewModel,
        onNavigateBack: (() -> Void)? = nil,
        onExportReady: ((RedactedDiagnosticsExport) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onNavigateBack = onNavigateBack
        self.onExportReady = onExportReady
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
                    Task { await viewModel.confirmClearVolatileCache(confirmed) }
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
            Text("Diagnostics")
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
            .accessibilityLabel("Refresh diagnostics")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Collecting redacted diagnostics", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load diagnostics",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded(let snapshot):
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

                    DiagnosticsRuntimeCardView(snapshot: snapshot)

                    DiagnosticsCacheHealthCardView(
                        storage: snapshot.storage,
                        isBusy: viewModel.isPerformingAction,
                        onRequestClearCache: { viewModel.requestClearVolatileCacheConfirmation() }
                    )

                    DiagnosticsExportCardView(
                        logs: snapshot.recentLogs,
                        lastExport: viewModel.lastExportedBundle,
                        isBusy: viewModel.isPerformingAction,
                        onCopyBundle: {
                            Task { _ = await viewModel.copyRedactedBundle() }
                        },
                        onExportBundle: {
                            Task {
                                if let bundle = await viewModel.exportRedactedBundle() {
                                    onExportReady?(bundle)
                                }
                            }
                        }
                    )
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .refreshable {
                await viewModel.load()
            }
        }
    }

    private var offlineBanner: some View {
        HStack(spacing: 8) {
            Image(systemName: "wifi.slash")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(palette.warning.color)
            Text("Offline — diagnostics reflect local device health and cached telemetry.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
            Spacer()
        }
        .padding(12)
        .goatCardStyle(palette)
    }
}
