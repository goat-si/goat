import SwiftUI

public struct InboxTabView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Bindable public var workspace: WorkspaceViewModel

    public init(workspace: WorkspaceViewModel) {
        self.workspace = workspace
    }

    public var body: some View {
        let palette = GoatColorPalette.resolved(for: colorScheme)
        VStack(spacing: 0) {
            WorkspaceTabHeader(
                accountInitials: workspace.accountInitials,
                trailingSymbol: "arrow.clockwise",
                trailingAccessibilityLabel: "Refresh inbox",
                onAccountTap: { workspace.isMachinePickerPresented = true },
                onTrailingTap: { Task { await workspace.refresh() } }
            ) {
                HStack(spacing: 8) {
                    Text("Inbox")
                        .font(GoatTokens.Typography.headerTitle)
                        .foregroundStyle(palette.foreground.color)
                    if workspace.needsYouCount > 0 {
                        Text("\(workspace.needsYouCount)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.primaryForeground.color)
                            .goatTabularDigits()
                            .padding(.horizontal, 8)
                            .padding(.vertical, 2)
                            .background(palette.attention.color)
                            .clipShape(Capsule())
                    }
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
            VStack(spacing: 12) {
                ProgressView().tint(palette.primary.color)
                Text("Checking decisions")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed(let message):
            VStack(spacing: 12) {
                Image(systemName: "tray.fill")
                    .font(.system(size: 26))
                    .foregroundStyle(palette.warning.color)
                Text("Inbox unavailable")
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(message)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 300)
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
            }
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .loaded(let snapshot):
            if snapshot.inboxItems.isEmpty {
                VStack(spacing: 10) {
                    Image(systemName: "checkmark.circle")
                        .font(.system(size: 28, weight: .regular))
                        .foregroundStyle(palette.statusOnline.color)
                    Text("All caught up")
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text("Approvals, questions, and pull request reviews awaiting you appear here.")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 280)
                }
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(spacing: GoatTokens.Layout.sectionSpacing) {
                        ForEach(snapshot.inboxItems) { item in
                            decisionCard(item, palette: palette)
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

    private func decisionCard(_ item: InboxDecisionItem, palette: GoatColorPalette) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Circle()
                    .fill(palette.attention.color)
                    .frame(
                        width: GoatTokens.Layout.attentionDotSize,
                        height: GoatTokens.Layout.attentionDotSize
                    )
                Text(item.sourceLabel)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                if item.requiresBiometricApproval {
                    Image(systemName: "faceid")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                }
                Spacer()
                Text(item.ageLabel)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            Text(item.title)
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)

            Text(item.summary)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            HStack(spacing: 10) {
                Button {
                    Task { await workspace.resolveDecision(id: item.id, action: .approve) }
                } label: {
                    Text("Approve")
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.primaryForeground.color)
                        .frame(maxWidth: .infinity)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.primary.color)
                        .clipShape(Capsule())
                }
                .buttonStyle(.plain)

                Button {
                    Task { await workspace.resolveDecision(id: item.id, action: .deny) }
                } label: {
                    Text("Deny")
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.foreground.color)
                        .frame(maxWidth: .infinity)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(Capsule())
                        .overlay(
                            Capsule()
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                }
                .buttonStyle(.plain)

                Button {
                    workspace.openThread(id: item.threadID)
                } label: {
                    Image(systemName: "arrow.up.right")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(Circle())
                        .overlay(
                            Circle()
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Open thread")
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }
}
