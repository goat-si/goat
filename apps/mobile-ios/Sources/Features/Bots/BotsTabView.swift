import SwiftUI

/// Exact 1:1 RN `BotsTabScreen` rebuild:
/// - `WorkspaceTabHeader` (`AccountAvatar` | `MachinePill` | `+` New bot, NO bottom divider)
/// - Zero search bar, zero filter bar, zero running/scheduled counter, zero card-per-bot soup
/// - Pinned `66x66` bot faces + sleek `"Bots"` flat `BotRow` list directly on `screen` canvas
public struct BotsTabView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var workspace: WorkspaceViewModel
    @State private var viewModel = BotsViewModel()

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
    }

    public var body: some View {
        let primaryAction = viewModel.resolvePrimaryHeaderAction(snapshot: workspace.snapshot)
        let machines = workspace.snapshot?.machines ?? []

        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: "plus",
                trailingAccessibilityLabel: trailingHeaderLabel(for: primaryAction),
                onAccountTap: { workspace.presentAccountMenu() },
                onTrailingTap: {
                    triggerPrimaryAction(primaryAction)
                }
            ) {
                WorkspaceMachinePill(
                    machine: workspace.snapshot?.activeMachine,
                    machines: machines,
                    needsYouCount: workspace.needsYouCount
                ) {
                    workspace.isMachinePickerPresented = true
                }
            }

            content
        }
        .background(palette.screen.color)
        .onChange(of: workspace.pendingBotsComposeNonce) { _, _ in
            consumePendingBotsComposeIfNeeded()
        }
        .task {
            consumePendingBotsComposeIfNeeded()
        }
        .sheet(
            item: $viewModel.launchingBot,
            onDismiss: { viewModel.cancelQuickLaunch() }
        ) { bot in
            BotQuickPromptSheetView(bot: bot, viewModel: viewModel) {
                Task {
                    let expectedTab = workspace.selectedTab
                    let expectedMachineID = workspace.snapshot?.activeMachine?.id
                    let expectedThreadID = workspace.selectedThreadID
                    let expectedThreadMachineID = workspace.selectedThreadMachineID
                    if let created = await viewModel.submitQuickLaunch(using: workspace.client) {
                        await workspace.refresh()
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
    }

    private func triggerPrimaryAction(_ action: BotsPrimaryHeaderAction) {
        switch action {
        case .quickLaunch(let bot):
            viewModel.beginQuickLaunch(for: bot)
        case .pairMachine:
            workspace.presentPairing()
        }
    }

    /// RN `WorkspaceMuseDock` `"Message GOAT"` explicitly targets the main GOAT bot (`WorkspaceMuseDock.tsx:158-164`)
    /// and never silently falls back to an unrelated member bot.
    private func consumePendingBotsComposeIfNeeded() {
        guard workspace.consumePendingBotsComposeRequest() else { return }
        if let mainBot = viewModel.resolveMainBot(in: workspace.snapshot) {
            viewModel.beginQuickLaunch(for: mainBot)
        } else if (workspace.snapshot?.machines ?? []).isEmpty {
            workspace.presentPairing()
        } else {
            workspace.isMachinePickerPresented = true
        }
    }

    private func openBot(_ bot: BotRosterItem) {
        if let threadID = bot.activeThreadID {
            let machineID = workspace.resolvedMachineID(for: bot, threadID: threadID)
            workspace.openThread(id: threadID, machineID: machineID)
        } else {
            viewModel.beginQuickLaunch(for: bot)
        }
    }

    @ViewBuilder
    private var content: some View {
        switch workspace.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading bots", rowCount: 3)
        case .failed(let message):
            GoatErrorStateView(
                title: "Bots unavailable",
                message: message,
                onRetry: { Task { await workspace.refresh() } },
                secondaryTitle: "Pair machine",
                onSecondary: { workspace.presentPairing() }
            )
        case .loaded(let snapshot):
            let bots = viewModel.filteredBots(from: snapshot.bots)
            if bots.isEmpty {
                GoatEmptyStateView(
                    symbolName: "cpu",
                    title: "No bots on this machine",
                    subtitle: "Pair a GOAT 2 host to talk with your bots and monitor active work.",
                    actionTitle: "Pair a machine",
                    onAction: { workspace.presentPairing() }
                )
            } else {
                let pinned = viewModel.pinnedBots(from: bots)
                let unpinned = viewModel.unpinnedBots(from: bots)
                let mainID = viewModel.mainBotID(in: bots)

                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        if !pinned.isEmpty {
                            pinnedGrid(pinned: pinned, mainID: mainID, allBots: bots)
                                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                                .padding(.top, 12)
                                .padding(.bottom, 20)
                        }

                        if !unpinned.isEmpty {
                            Text("Bots")
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.horizontal, 20)
                                .padding(.bottom, 4)

                            LazyVStack(spacing: 0) {
                                ForEach(Array(unpinned.enumerated()), id: \.element.id) { index, bot in
                                    BotRosterRowCard(
                                        bot: bot,
                                        showTrailingDivider: index < unpinned.count - 1,
                                        onOpenThread: { openBot(bot) },
                                        onQuickPrompt: { viewModel.beginQuickLaunch(for: bot) },
                                        onTogglePin: bot.id == mainID ? nil : {
                                            viewModel.togglePin(botID: bot.id, in: bots)
                                        }
                                    )
                                }
                            }
                            .padding(.bottom, 16)
                        }
                    }
                }
                .scrollIndicators(.hidden)
                .scrollDismissesKeyboard(.interactively)
                .refreshable {
                    await workspace.refresh()
                }
            }
        }
    }

    @ViewBuilder
    private func pinnedGrid(
        pinned: [BotRosterItem],
        mainID: String?,
        allBots: [BotRosterItem]
    ) -> some View {
        if pinned.count == 1, let solo = pinned.first {
            HStack {
                Spacer(minLength: 0)
                PinnedBotFaceItem(
                    bot: solo,
                    showStatusLine: true,
                    onOpen: { openBot(solo) },
                    onQuickPrompt: { viewModel.beginQuickLaunch(for: solo) },
                    onUnpin: nil
                )
                .frame(maxWidth: 280)
                Spacer(minLength: 0)
            }
        } else {
            let columns = Array(repeating: GridItem(.flexible(), spacing: 12, alignment: .top), count: 3)
            LazyVGrid(columns: columns, alignment: .center, spacing: 16) {
                ForEach(pinned) { bot in
                    PinnedBotFaceItem(
                        bot: bot,
                        showStatusLine: false,
                        onOpen: { openBot(bot) },
                        onQuickPrompt: { viewModel.beginQuickLaunch(for: bot) },
                        onUnpin: bot.id == mainID ? nil : {
                            viewModel.togglePin(botID: bot.id, in: allBots)
                        }
                    )
                }
            }
        }
    }

    private func trailingHeaderLabel(for action: BotsPrimaryHeaderAction) -> String {
        switch action {
        case .quickLaunch(let bot):
            return "New bot or prompt \(bot.name)"
        case .pairMachine:
            return "Pair a machine"
        }
    }
}
