import SwiftUI

public struct LibraryTabView: View {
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
                trailingSymbol: "gearshape",
                trailingAccessibilityLabel: "Connections and pairing",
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
                    identitySummaryCard(palette: palette)

                    switch workspace.loadState {
                    case .idle, .loading:
                        HStack(spacing: 10) {
                            ProgressView().tint(palette.primary.color)
                            Text("Loading library sections")
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        .padding(GoatTokens.Layout.cardPadding)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .goatCardStyle(palette)
                    case .failed(let message):
                        VStack(alignment: .leading, spacing: 8) {
                            Text("Library offline")
                                .font(GoatTokens.Typography.rowTitle)
                                .foregroundStyle(palette.foreground.color)
                            Text(message)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                            Button("Retry") {
                                Task { await workspace.refresh() }
                            }
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(palette.primaryForeground.color)
                            .padding(.horizontal, 16)
                            .padding(.vertical, 9)
                            .background(palette.primary.color)
                            .clipShape(Capsule())
                            .goatMinTouchTarget()
                        }
                        .padding(GoatTokens.Layout.cardPadding)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .goatCardStyle(palette)
                    case .loaded(let snapshot):
                        LazyVStack(spacing: 10) {
                            ForEach(snapshot.librarySections) { section in
                                libraryRow(section, palette: palette)
                            }
                        }
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .refreshable {
                await workspace.refresh()
            }
        }
        .background(palette.screen.color)
    }

    private func identitySummaryCard(palette: GoatColorPalette) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(workspace.identity.displayName)
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(workspace.identity.penChannel.rawValue.uppercased())
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
            }
            Text(workspace.identity.bundleIdentifier)
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private func libraryRow(_ section: LibrarySectionSummary, palette: GoatColorPalette) -> some View {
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
}
