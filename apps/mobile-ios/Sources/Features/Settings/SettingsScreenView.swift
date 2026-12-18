import SwiftUI

/// M4-C Settings surface covering Appearance, Notification Preferences, Privacy & Security
/// (`showAgentCursor`, biometric lock, protected apps), and Account sign-out/sign-in.
public struct SettingsScreenView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: SettingsViewModel
    public let onNavigateBack: (() -> Void)?
    public let onAppearanceApplied: ((AppearancePreference) -> Void)?

    public init(
        viewModel: SettingsViewModel,
        onNavigateBack: (() -> Void)? = nil,
        onAppearanceApplied: ((AppearancePreference) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onNavigateBack = onNavigateBack
        self.onAppearanceApplied = onAppearanceApplied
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
                    Task { await viewModel.confirmSignOut(confirmed) }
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
            Text("Settings")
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
            .accessibilityLabel("Refresh settings")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading settings", rowCount: 4)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load settings",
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

                    SettingsAppearanceCard(selected: snapshot.appearance) { pref in
                        Task {
                            if let saved = await viewModel.updateAppearance(pref) {
                                onAppearanceApplied?(saved)
                            }
                        }
                    }

                    SettingsNotificationPrefsCard(
                        snapshot: snapshot,
                        onTogglePush: { enabled in
                            Task { await viewModel.setPushNotificationsEnabled(enabled) }
                        },
                        onToggleQuietHours: { enabled in
                            Task { await viewModel.setQuietHoursEnabled(enabled) }
                        },
                        onSelectPrivacy: { mode in
                            Task { await viewModel.updateNotificationPrivacy(mode) }
                        }
                    )

                    SettingsPrivacySecurityCard(
                        snapshot: snapshot,
                        isBusy: viewModel.isMutating,
                        onToggleAgentCursor: { enabled in
                            Task { await viewModel.setShowAgentCursor(enabled) }
                        },
                        onToggleBiometricLock: { enabled in
                            Task { await viewModel.setRequireBiometricLock(enabled) }
                        },
                        onToggleProtectedApp: { appID in
                            Task { await viewModel.toggleProtectedApp(appID: appID) }
                        }
                    )

                    SettingsAccountCard(
                        account: snapshot.account,
                        isBusy: viewModel.isMutating,
                        onRequestSignOut: { viewModel.requestSignOutConfirmation() },
                        onSignBackIn: { Task { await viewModel.signBackIn() } }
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
            Text("Offline mode — changes apply locally and sync once a host reconnects.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
            Spacer()
        }
        .padding(12)
        .goatCardStyle(palette)
    }
}
