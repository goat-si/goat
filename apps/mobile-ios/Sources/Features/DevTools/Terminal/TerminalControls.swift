import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// RN TerminalOverlayControls.tsx:36-69,313-355 and terminalInput.ts:18-24.
struct TerminalKeyBar: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var viewModel: TerminalViewModel
    @Binding var showCompose: Bool
    let dismissKeyboard: () -> Void
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    /// RN colors the key bar from the terminal theme (`TerminalOverlayControls.tsx:318-324`), so it follows Light and Dark.
    private var theme: TerminalThemeSpec { .make(dark: colorScheme == .dark) }

    var body: some View {
        HStack(spacing: 8) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(terminalKeyBarKeys(isMac: viewModel.access.isMac), id: \.self) { key in
                        let active = isActive(key)
                        let isMultiChar = key.count > 1
                        Button {
                            activate(key)
                        } label: {
                            Text(terminalKeyTitle(key, locale: language))
                                // RN upper-cases modifier and clear labels (TerminalOverlayControls.tsx:336-340).
                                .textCase(["ctrl", "alt", "cmd", "clear"].contains(key) ? .uppercase : nil)
                                .font(.system(size: isMultiChar ? 14 : 15, weight: .medium))
                                .foregroundStyle(active ? palette.primaryForeground.color : theme.foregroundColor.color)
                                .padding(.horizontal, isMultiChar ? 12 : 0)
                                .frame(minWidth: isMultiChar ? 56 : GoatTokens.Layout.minTouchTarget,
                                       minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(
                                    active ? palette.primary.color : palette.card.color,
                                    in: Capsule()
                                )
                                .overlay(
                                    Capsule().strokeBorder(
                                        active ? Color.clear : palette.border.color,
                                        lineWidth: GoatTokens.Layout.hairlineWidth
                                    )
                                )
                                .shadow(
                                    color: Color.black.opacity(colorScheme == .dark ? 0.22 : 0.06),
                                    radius: 2,
                                    x: 0,
                                    y: 1
                                )
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(terminalKeyAccessibilityLabel(key, locale: language))
                        .accessibilityAddTraits(active ? .isSelected : [])
                    }
                }
                .padding(.leading, 8)
                .padding(.trailing, 4)
                .padding(.vertical, 4)
            }
            Button(action: dismissKeyboard) {
                Image(systemName: "keyboard.chevron.compact.down")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(theme.foregroundColor.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .background(palette.card.color, in: Circle())
                    .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                    .shadow(
                        color: Color.black.opacity(colorScheme == .dark ? 0.22 : 0.06),
                        radius: 2,
                        x: 0,
                        y: 1
                    )
            }
            .buttonStyle(.plain)
            .accessibilityLabel(TerminalL10n.string(.dismissKeyboard, locale: language))
            .padding(.trailing, 8)
        }
        .frame(minHeight: 53)
        .background(theme.backgroundColor.color)
        .overlay(alignment: .top) {
            Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth)
        }
        .disabled(!viewModel.access.canOperate)
    }

    private func isActive(_ key: String) -> Bool {
        if key == "ctrl" { return viewModel.pendingModifier.pending == .ctrl }
        if key == "alt" || key == "cmd" { return viewModel.pendingModifier.pending == .meta }
        return false
    }

    private func activate(_ key: String) {
        let composition = viewModel.flushComposition?() ?? ""
        // One queue with the keyboard, so a modifier never lands behind later typing (RN ThreadTerminalRouteScreen.tsx:739-742).
        viewModel.enqueueInput {
            if !composition.isEmpty {
                guard await viewModel.writeTerminal(composition, applyingModifier: false) else { return }
            }
            switch key {
            case "ctrl": viewModel.pendingModifier.toggle(.ctrl)
            case "alt", "cmd": viewModel.pendingModifier.toggle(.meta)
            case "compose": showCompose = true
            case "browse": viewModel.browseMode = true
            case "clear":
                viewModel.pendingModifier = TerminalPendingModifier()
                await viewModel.clearScrollback()
            case "paste":
                #if canImport(UIKit)
                if let text = UIPasteboard.general.string { _ = await viewModel.writeTerminal(terminalPlainPaste(text)) }
                #endif
            default:
                _ = await viewModel.writeTerminal(terminalKeySequence(key))
            }
        }
    }

}

/// The text size a pinch would lead to. The accessible way to the same setting is the menu with A- and A+.
struct TerminalPinchSizeLabel: View {
    @Environment(\.goatPalette) private var palette
    let size: Double
    let theme: TerminalThemeSpec

    var body: some View {
        Text(SettingsAppearanceMath.pointsLabel(size, fractionDigits: 1))
            .font(.system(size: 15, weight: .medium))
            .monospacedDigit()
            .foregroundStyle(theme.foregroundColor.color)
            .padding(.horizontal, 14)
            .frame(minHeight: 36)
            .background(theme.backgroundColor.color, in: Capsule())
            .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

/// RN TerminalComposeSheet.tsx:18-44,50-98 sends one bracketed paste.
struct TerminalComposeView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func t(_ key: TerminalL10n.Key) -> String { TerminalL10n.string(key, locale: language) }
    @Bindable var viewModel: TerminalViewModel
    @State private var text = ""
    /// RN disables both buttons while a send is in flight (TerminalComposeSheet.tsx:25-34,77-93).
    @State private var sending = false
    @State private var asksToDiscard = false

    private var canSend: Bool { !text.isEmpty && !sending }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                Text(t(.typeOrDictateMultiLineInputThenSendAsA))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                TextEditor(text: $text)
                    .font(.system(size: 16))
                    .foregroundStyle(palette.foreground.color)
                    .scrollContentBackground(.hidden)
                    .padding(8)
                    .frame(height: 168)
                    .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .accessibilityLabel(t(.terminalInput))
                    .overlay(alignment: .topLeading) {
                        if text.isEmpty {
                            Text(t(.writeACommandOrMessage))
                                .font(.system(size: 16))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.top, 16)
                                .padding(.leading, 13)
                                .allowsHitTesting(false)
                        }
                    }
                HStack(spacing: 12) {
                    Button { send(false) } label: {
                        Text(t(.paste))
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(palette.groupedCard.color, in: Capsule())
                            .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    }
                    .buttonStyle(.plain)
                    .disabled(!canSend)
                    .opacity(canSend ? 1 : 0.45)

                    Button { send(true) } label: {
                        HStack(spacing: 6) {
                            if sending { ProgressView().controlSize(.small).tint(palette.primaryForeground.color) }
                            Text(t(.sendEnter))
                                .font(.subheadline.weight(.semibold))
                        }
                        .foregroundStyle(palette.primaryForeground.color)
                        .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.primary.color, in: Capsule())
                    }
                    .buttonStyle(.plain)
                    .disabled(!canSend)
                    .opacity(canSend ? 1 : 0.45)
                }
                .padding(.top, 4)
                Spacer(minLength: 0)
            }
            .padding(16)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(t(.composeCommand))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { if text.isBlank { dismiss() } else { asksToDiscard = true } } label: {
                        Image(systemName: "xmark")
                            .foregroundStyle(palette.icon.color)
                    }
                    .accessibilityLabel(GoatL10n.string(.actionClose, locale: language))
                    .disabled(sending)
                }
            }
        }
        .presentationDetents([.medium, .large])
        .goatKeepsUnsavedText(!text.isBlank, isBusy: sending, asksToDiscard: $asksToDiscard) { dismiss() }
    }

    private func send(_ enter: Bool) {
        guard !sending else { return }
        sending = true
        let payload = terminalBracketedPaste(text, sendEnter: enter)
        viewModel.enqueueInput(onDropped: { sending = false }) {
            let sent = await viewModel.writeTerminal(payload)
            sending = false
            if sent { dismiss() }
        }
    }
}

/// iOS 26 uses native `.navigationSubtitle` so Title + Subtitle sit left-aligned next to the circular glass back button
/// (matching RN `AppBar` in Screenshots 1–2); earlier systems fall back to `.principal`.
struct TerminalHeaderTitleModifier: ViewModifier {
    let subtitle: String?
    let theme: TerminalThemeSpec
    @Environment(\.locale) private var locale
    private var title: String { TerminalL10n.string(.title, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) }

    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            if let subtitle {
                content.navigationSubtitle(subtitle)
            } else {
                content
            }
        } else {
            content.toolbar {
                ToolbarItem(placement: .principal) {
                    VStack(spacing: 0) {
                        Text(title).font(.headline).foregroundStyle(theme.foregroundColor.color)
                        if let subtitle {
                            Text(subtitle).font(.caption).foregroundStyle(theme.mutedForegroundColor.color).lineLimit(1)
                        }
                    }
                }
            }
        }
        #else
        content.toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 0) {
                    Text(title).font(.headline).foregroundStyle(theme.foregroundColor.color)
                    if let subtitle {
                        Text(subtitle).font(.caption).foregroundStyle(theme.mutedForegroundColor.color).lineLimit(1)
                    }
                }
            }
        }
        #endif
    }
}

/// Floating chrome uses native glass on iOS 26 and a material rim on older systems.
private struct TerminalGlassCircle: ViewModifier {
    let palette: GoatColorPalette
    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 26, macOS 26, *) {
            GlassEffectContainer { content.glassEffect(.regular, in: .circle) }
        } else {
            content.background(.ultraThinMaterial, in: Circle())
                .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        }
    }
}

extension View {
    func terminalGlassCircle(palette: GoatColorPalette) -> some View { modifier(TerminalGlassCircle(palette: palette)) }
}
