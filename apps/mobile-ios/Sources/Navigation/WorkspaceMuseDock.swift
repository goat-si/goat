import SwiftUI

/// RN `WorkspaceMuseDock` (`WorkspaceMuseDock.tsx:139-310`) on floating glass: the composer pill on Bots and
/// Threads (Message GOAT / New thread, or New terminal under the Terminals filter) over the four-tab row.
/// The field takes text in place. While the keyboard is up for it only the tabs leave, and with a keyboard for another field the shell
/// removes the whole dock. No tab is selected and no pill shows while Settings is open.
struct WorkspaceMuseDock: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: WorkspaceViewModel
    var keyboardUp = false
    var draft = WorkspaceDockDraft.shared

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let navigator = viewModel.navigator
        let placeholder = viewModel.localizedDockComposerPlaceholder(locale: effectiveLocale)

        WorkspaceGlassGroup(spacing: 6) {
            VStack(spacing: placeholder == nil ? 0 : 6) {
                if let placeholder {
                    if viewModel.dockTakesText {
                        WorkspaceDockField(placeholder: placeholder, tab: navigator.selectedTab, draft: draft, open: viewModel.openDockMessage)
                            .id(navigator.selectedTab)
                    } else {
                        Button { viewModel.dockComposerTapped() } label: {
                            HStack(spacing: 8) {
                                WorkspaceDockField.plus(palette)
                                Text(placeholder)
                                    .font(.system(size: 15))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(1)
                                Spacer(minLength: 0)
                            }
                            .padding(.horizontal, 12)
                            .workspaceDockPill(palette)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(placeholder)
                    }
                }

                if !keyboardUp {
                    WorkspaceTabStrip(
                        slots: WorkspaceTab.allCases.map { .tab($0) },
                        selected: navigator.isSettingsOpen ? nil : .tab(navigator.selectedTab),
                        needsYouCount: viewModel.needsYouCount,
                        onSelect: { slot in
                            if case .tab(let tab) = slot { navigator.dockSelect(tab) }
                        }
                    )
                }
            }
            .padding(7)
            .workspaceFloatingGlass(
                palette,
                in: RoundedRectangle(cornerRadius: placeholder == nil ? 30 : 28, style: .continuous),
                tint: WorkspaceGlassChrome.dockTint(for: palette),
                hairline: true
            )
        }
        .onChange(of: navigator.path.isEmpty) { _, isHome in if isHome { draft.keep() } }
    }
}

/// The field of the dock. Plus goes on in the full composer with the same words, where files and the model are chosen.
struct WorkspaceDockField: View {
    @Environment(\.goatPalette) private var palette
    let placeholder: String
    let tab: WorkspaceTab
    @Bindable var draft: WorkspaceDockDraft
    let open: (_ sends: Bool) -> Void
    @FocusState private var isFocused: Bool

    var body: some View {
        let isBlank = draft[tab].allSatisfy(\.isWhitespace)
        HStack(alignment: .bottom, spacing: 0) {
            Button { open(false) } label: { Self.plus(palette).goatMinTouchTarget() }
                .accessibilityLabel(GoatBotChatCopy.addToMessage)
            TextField(placeholder, text: $draft[tab], prompt: Text(placeholder).foregroundStyle(palette.foregroundMuted.color), axis: .vertical)
                .accessibilityLabel(placeholder)
                .font(.system(size: 15))
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .lineLimit(1...4)
                .focused($isFocused)
                .padding(.vertical, 12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
                .onTapGesture { isFocused = true }
            if !isBlank {
                Button { open(true) } label: {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.screen.color)
                        .frame(width: 32, height: 32)
                        .background(Circle().fill(palette.foreground.color))
                        .goatMinTouchTarget()
                }
                .accessibilityLabel(GoatL10n.string(.actionSend))
            }
        }
        .buttonStyle(.plain)
        .padding(.trailing, isBlank ? 12 : 0)
        .workspaceDockPill(palette)
        .onChange(of: isFocused) { _, focused in draft.isFocused = focused }
        .onDisappear { draft.isFocused = false }
    }

    static func plus(_ palette: GoatColorPalette) -> some View {
        Image(systemName: "plus")
            .font(.system(size: 17, weight: .medium))
            .foregroundStyle(palette.icon.color)
            .frame(width: 24, height: 24)
            .accessibilityHidden(true)
    }
}

private extension View {
    func workspaceDockPill(_ palette: GoatColorPalette) -> some View {
        let shape = RoundedRectangle(cornerRadius: GoatTokens.Layout.minTouchTarget / 2, style: .continuous)
        return frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.screen.color.opacity(RNWorkspaceSurfaces.isDark(palette) ? 0.42 : 0.55))
            .clipShape(shape)
            .overlay(shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            .contentShape(shape)
    }
}
