import SwiftUI

/// RN `WorkspaceMuseDock` (`WorkspaceMuseDock.tsx:139-310`) on floating glass: the composer pill on Bots and
/// Threads (Message GOAT / New thread, or New terminal under the Terminals filter) over the four-tab row.
/// The shell removes it while the keyboard is up. No tab is selected and no pill shows while Settings is open.
struct WorkspaceMuseDock: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: WorkspaceViewModel

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let navigator = viewModel.navigator
        let placeholder = viewModel.localizedDockComposerPlaceholder(locale: effectiveLocale)
        let isDark = RNWorkspaceSurfaces.isDark(palette)

        WorkspaceGlassGroup(spacing: 6) {
            VStack(spacing: placeholder == nil ? 0 : 6) {
                if let placeholder {
                    Button {
                        viewModel.dockComposerTapped()
                    } label: {
                        HStack(spacing: 8) {
                            Image(systemName: "plus")
                                .font(.system(size: 17, weight: .medium))
                                .foregroundStyle(palette.icon.color)
                                .frame(width: 24, height: 24)
                                .accessibilityHidden(true)
                            Text(placeholder)
                                .font(.system(size: 15, weight: .regular))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                            Spacer(minLength: 0)
                        }
                        .padding(.horizontal, 12)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.screen.color.opacity(isDark ? 0.42 : 0.55))
                        .clipShape(Capsule())
                        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                        .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(placeholder)
                }

                WorkspaceTabStrip(
                    slots: WorkspaceTab.allCases.map { .tab($0) },
                    selected: navigator.isSettingsOpen ? nil : .tab(navigator.selectedTab),
                    needsYouCount: viewModel.needsYouCount,
                    onSelect: { slot in
                        if case .tab(let tab) = slot { navigator.dockSelect(tab) }
                    }
                )
            }
            .padding(7)
            .workspaceFloatingGlass(
                palette,
                in: RoundedRectangle(cornerRadius: placeholder == nil ? 30 : 28, style: .continuous),
                tint: WorkspaceGlassChrome.dockTint(for: palette),
                hairline: true
            )
        }
    }
}
