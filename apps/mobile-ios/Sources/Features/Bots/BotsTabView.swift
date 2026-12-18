import Foundation
import Observation
import SwiftUI

/// Presentation ViewModel for the Bots tab (ready to bind `GoatBotRosterCore` from M2-A).
@Observable
@MainActor
public final class BotsViewModel {
    public var searchQuery: String = ""

    public init() {}

    public func filteredBots(from bots: [BotRosterItem]) -> [BotRosterItem] {
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return bots }
        return bots.filter {
            $0.name.localizedCaseInsensitiveContains(trimmed)
                || $0.roleSummary.localizedCaseInsensitiveContains(trimmed)
                || $0.machineName.localizedCaseInsensitiveContains(trimmed)
        }
    }
}

public struct BotsTabView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable public var workspace: WorkspaceViewModel
    @State private var viewModel = BotsViewModel()

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
    }

    public var body: some View {
        let palette = GoatColorPalette.resolved(for: colorScheme)
        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: "plus",
                trailingAccessibilityLabel: "Pair machine or add bot",
                onAccountTap: { workspace.isMachinePickerPresented = true },
                onTrailingTap: { workspace.presentPairing() }
            ) {
                WorkspaceMachinePill(machine: workspace.snapshot?.activeMachine) {
                    workspace.isMachinePickerPresented = true
                }
            }

            Divider().overlay(palette.border.color)

            content(palette: palette)
        }
        .background(palette.screen.color)
    }

    @ViewBuilder
    private func content(palette: GoatColorPalette) -> some View {
        switch workspace.loadState {
        case .idle, .loading:
            loadingState(palette: palette)
        case .failed(let message):
            errorState(message: message, palette: palette)
        case .loaded(let snapshot):
            let bots = viewModel.filteredBots(from: snapshot.bots)
            if bots.isEmpty {
                emptyState(palette: palette)
            } else {
                ScrollView {
                    LazyVStack(spacing: GoatTokens.Layout.sectionSpacing) {
                        ForEach(bots) { bot in
                            botRow(bot, palette: palette)
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
                .refreshable {
                    await workspace.refresh()
                }
            }
        }
    }

    private func botRow(_ bot: BotRosterItem, palette: GoatColorPalette) -> some View {
        Button {
            if let threadID = bot.activeThreadID {
                workspace.openThread(id: threadID)
            }
        } label: {
            HStack(spacing: 12) {
                ZStack(alignment: .topTrailing) {
                    GoatBotGlyphView(
                        size: 36,
                        inkColor: palette.icon.color,
                        eyeColor: palette.card.color
                    )
                    .padding(6)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))

                    if bot.needsYou {
                        Circle()
                            .fill(palette.attention.color)
                            .frame(
                                width: GoatTokens.Layout.attentionDotSize,
                                height: GoatTokens.Layout.attentionDotSize
                            )
                            .offset(x: 2, y: -2)
                    }
                }

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(bot.name)
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                        Circle()
                            .fill(activityColor(bot.activityState, palette: palette))
                            .frame(width: 7, height: 7)
                    }
                    Text(bot.roleSummary)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                    Text(bot.machineName)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }

                Spacer(minLength: 8)

                if bot.unreadCount > 0 {
                    Text("\(bot.unreadCount)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.primaryForeground.color)
                        .goatTabularDigits()
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(palette.primary.color)
                        .clipShape(Capsule())
                }
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .goatCardStyle(palette)
        }
        .buttonStyle(.plain)
    }

    private func activityColor(_ state: BotActivityState, palette: GoatColorPalette) -> Color {
        switch state {
        case .working:
            return palette.statusOnline.color
        case .needsAttention:
            return palette.attention.color
        case .idle:
            return palette.iconMuted.color
        case .offline:
            return palette.danger.color
        }
    }

    private func loadingState(palette: GoatColorPalette) -> some View {
        VStack(spacing: 12) {
            ProgressView()
                .tint(palette.primary.color)
            Text("Loading bots")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func emptyState(palette: GoatColorPalette) -> some View {
        VStack(spacing: 12) {
            GoatBotGlyphView(size: 38, inkColor: palette.iconMuted.color, eyeColor: palette.screen.color)
            Text("No bots on this machine")
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
            Text("Pair a GOAT 2 host to see active bots and start conversations.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 280)
            Button("Pair a machine") {
                workspace.presentPairing()
            }
            .font(GoatTokens.Typography.pill)
            .foregroundStyle(palette.primaryForeground.color)
            .padding(.horizontal, 18)
            .padding(.vertical, 11)
            .background(palette.primary.color)
            .clipShape(Capsule())
            .goatMinTouchTarget()
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func errorState(message: String, palette: GoatColorPalette) -> some View {
        VStack(spacing: 12) {
            Image(systemName: "exclamationmark.triangle")
                .font(.system(size: 26, weight: .medium))
                .foregroundStyle(palette.warning.color)
            Text("Bots unavailable")
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 300)
            HStack(spacing: 10) {
                Button("Retry") {
                    Task { await workspace.refresh() }
                }
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(palette.primaryForeground.color)
                .padding(.horizontal, 18)
                .padding(.vertical, 10)
                .background(palette.primary.color)
                .clipShape(Capsule())
                .goatMinTouchTarget()

                Button("Pair machine") {
                    workspace.presentPairing()
                }
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(palette.groupedCard.color)
                .clipShape(Capsule())
                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: 1))
                .goatMinTouchTarget()
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
