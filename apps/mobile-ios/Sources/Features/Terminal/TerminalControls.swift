import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// RN TerminalOverlayControls.tsx:36-69,208-258 and terminalInput.ts:18-24.
struct TerminalKeyBar: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Bindable var viewModel: TerminalViewModel
    @Binding var showCompose: Bool
    let dismissKeyboard: () -> Void
    /// RN colors the key bar from the terminal theme (`TerminalOverlayControls.tsx:221-240`), so it follows Light and Dark.
    private var theme: TerminalThemeSpec { .make(dark: colorScheme == .dark) }

    var body: some View {
        HStack(spacing: 0) {
          ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(terminalToolbarKeys(isMac: viewModel.access.isMac), id: \.self) { key in
                    Button(key) { activate(key) }
                        // RN upper-cases modifier and clear labels (TerminalOverlayControls.tsx:336-340).
                        .textCase(["ctrl", "alt", "cmd", "clear"].contains(key) ? .uppercase : nil)
                        .font(GoatTokens.Typography.mono)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .foregroundStyle(theme.foregroundColor.color)
                        .background(isActive(key) ? theme.mutedForegroundColor.color.opacity(0.35) : .clear)
                        .accessibilityAddTraits(isActive(key) ? .isSelected : [])
                }
            }.padding(.horizontal, 8)
          }
          Button(action: dismissKeyboard) {
              Image(systemName: "keyboard.chevron.compact.down")
                  .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
          }.accessibilityLabel("Dismiss keyboard")
        }
        .disabled(!viewModel.access.canOperate)
        .terminalGlass(palette: palette)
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
                let sequences = ["↑": "\u{1b}[A", "↓": "\u{1b}[B", "←": "\u{1b}[D", "→": "\u{1b}[C",
                                 "esc": "\u{1b}", "tab": "\t", "home": "\u{1b}[H", "end": "\u{1b}[F",
                                 "pgup": "\u{1b}[5~", "pgdn": "\u{1b}[6~"]
                _ = await viewModel.writeTerminal(sequences[key] ?? key)
            }
        }
    }

}

/// RN TerminalComposeSheet.tsx:18-44,73-94 sends one bracketed paste.
struct TerminalComposeView: View {
    @Environment(\.dismiss) private var dismiss
    @Bindable var viewModel: TerminalViewModel
    @State private var text = ""
    /// RN disables both buttons while a send is in flight (TerminalComposeSheet.tsx:25-34,77-93).
    @State private var sending = false

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                Text("Type or dictate multi-line input, then send as a single paste.")
                    .font(.caption).foregroundStyle(.secondary)
                TextEditor(text: $text)
                    .frame(minHeight: 168)
                    .accessibilityLabel("Terminal input")
                    .overlay(alignment: .topLeading) {
                        if text.isEmpty {
                            Text("Write a command or message…")
                                .foregroundStyle(.secondary)
                                .padding(.top, 8).padding(.leading, 5)
                                .allowsHitTesting(false)
                        }
                    }
                HStack {
                    Button("Paste") { send(false) }.disabled(text.isEmpty || sending)
                    Spacer()
                    Button("Send & Enter") { send(true) }.disabled(text.isEmpty || sending)
                }
                Spacer()
            }.padding().navigationTitle("Compose command")
        }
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

/// Floating chrome uses native glass on iOS 26 and a material rim on older systems.
private struct TerminalGlass: ViewModifier {
    let palette: GoatColorPalette
    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 26, macOS 26, *) {
            GlassEffectContainer { content.glassEffect(.regular, in: .capsule) }
        } else {
            content.background(.ultraThinMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        }
    }
}

extension View {
    func terminalGlass(palette: GoatColorPalette) -> some View { modifier(TerminalGlass(palette: palette)) }
}
