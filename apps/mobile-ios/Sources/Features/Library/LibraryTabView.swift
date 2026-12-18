import SwiftUI

public struct LibraryTabView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var workspace: WorkspaceViewModel
    @State private var viewModel = LibraryViewModel()
    @State private var activeDevSheet: ThreadDevSurfaceSheet?
    @State private var pendingDiffScope: DiffScope = .branchBase

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
    }

    public var body: some View {
        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: "plus",
                trailingAccessibilityLabel: "Pair new machine",
                onAccountTap: { workspace.isMachinePickerPresented = true },
                onTrailingTap: { workspace.presentPairing() }
            ) {
                Text("Library")
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
            }

            Divider().overlay(palette.border.color)

            ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    if let error = viewModel.actionErrorMessage {
                        Text(error)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.danger.color)
                    }

                    ConnectedMachinesSettingsCard(
                        machines: workspace.snapshot?.machines ?? [],
                        activeMachineID: workspace.snapshot?.activeMachine?.id,
                        onManageHosts: { workspace.isMachinePickerPresented = true },
                        onPairNew: { workspace.presentPairing() }
                    )

                    if let sections = workspace.snapshot?.librarySections, !sections.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Workspace library")
                                .font(GoatTokens.Typography.sectionTitle)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.horizontal, 4)

                            ForEach(sections) { section in
                                libraryRow(section)
                            }
                        }
                    }

                    settingsContent
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .refreshable {
                await workspace.refresh()
                await viewModel.load(using: workspace.client, identity: workspace.identity)
            }
        }
        .background(palette.screen.color)
        .sheet(item: $activeDevSheet) { sheet in
            Group {
                switch sheet {
                case .diff:
                    DiffViewerView(
                        viewModel: DiffViewerViewModel(
                            threadID: workspace.selectedThreadID,
                            initialScope: pendingDiffScope,
                            client: workspace.client
                        )
                    )
                case .files:
                    FilesBrowserView(
                        viewModel: FilesBrowserViewModel(
                            threadID: workspace.selectedThreadID,
                            client: workspace.client
                        )
                    )
                case .terminal:
                    TerminalView(
                        viewModel: TerminalViewModel(
                            threadID: workspace.selectedThreadID,
                            client: workspace.client
                        )
                    )
                case .pullRequests:
                    PullRequestsView(
                        viewModel: PullRequestsViewModel(client: workspace.client),
                        onJumpToDiff: { _ in
                            pendingDiffScope = .branchBase
                            activeDevSheet = .diff
                        }
                    )
                }
            }
            .environment(\.goatPalette, palette)
        }
        .task {
            if case .idle = viewModel.settingsState {
                await viewModel.load(using: workspace.client, identity: workspace.identity)
                if let savedAppearance = viewModel.settings?.appearance {
                    workspace.applyAppearance(savedAppearance)
                }
            }
        }
    }

    @ViewBuilder
    private var settingsContent: some View {
        switch viewModel.settingsState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading device settings", rowCount: 2)
        case .failed(let message):
            VStack(alignment: .leading, spacing: 10) {
                Text("Device settings offline")
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(message)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                GoatPrimaryButton("Retry") {
                    Task { await viewModel.load(using: workspace.client, identity: workspace.identity) }
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        case .loaded(let settings):
            NotificationPrivacySettingsCard(selectedMode: settings.notificationPrivacy) { mode in
                Task { await viewModel.updateNotificationPrivacy(mode, using: workspace.client) }
            }

            AppearanceSettingsCard(selectedPreference: settings.appearance) { pref in
                Task {
                    if let saved = await viewModel.updateAppearance(pref, using: workspace.client) {
                        workspace.applyAppearance(saved)
                    }
                }
            }

            StorageAndCacheCard(
                storage: settings.storage,
                clearState: viewModel.cacheClearState
            ) {
                Task { await viewModel.clearVolatileCache(using: workspace.client) }
            }

            DiagnosticsAndBuildCard(
                diagnostics: settings.diagnostics,
                cutoverState: workspace.cutoverState
            ) {
                Task { await workspace.retryCutoverMigration() }
            }
        }
    }

    private func libraryRow(_ section: LibrarySectionSummary) -> some View {
        Button {
            if section.id == "pull-requests" {
                activeDevSheet = .pullRequests
            }
        } label: {
            HStack(spacing: 12) {
                Image(systemName: section.sfSymbol)
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 36, height: 36)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))

                VStack(alignment: .leading, spacing: 2) {
                    Text(section.title)
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text(section.subtitle)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }

                Spacer(minLength: 8)

                Text("\(section.itemCount)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()

                Image(systemName: "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .goatCardStyle(palette)
        }
        .buttonStyle(.plain)
    }
}
