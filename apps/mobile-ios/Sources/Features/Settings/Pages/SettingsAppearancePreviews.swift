import SwiftUI

struct SettingsSchemePreview: View {
    @Environment(\.goatPalette) private var palette
    let mode: SettingsThemeMode
    let light: GoatThemePaletteID
    let dark: GoatThemePaletteID

    var body: some View {
        ZStack(alignment: .bottom) {
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(palette.screen.color)
                .overlay {
                    RoundedRectangle(cornerRadius: 16, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: 1)
                }
            HStack(spacing: 0) {
                if mode != .dark {
                    pane(light.previewSwatch(for: .light), compact: mode == .system)
                }
                if mode != .light {
                    pane(dark.previewSwatch(for: .dark), compact: mode == .system)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))
            .padding(3)
            Capsule()
                .fill(palette.foregroundMuted.color)
                .frame(width: 16, height: 3)
                .padding(.bottom, 5)
        }
        .frame(width: 56, height: 96)
        .accessibilityHidden(true)
    }

    private func pane(_ swatch: GoatThemePreviewSwatch, compact: Bool) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            // Top header bar (18pt band with primary dot + muted title bar, ThemeAppearanceSection.tsx)
            HStack(spacing: 3) {
                Circle().fill(swatch.accent.color).frame(width: 5, height: 5)
                Capsule().fill(swatch.primaryInk.color.opacity(0.35)).frame(height: 3)
            }
            .frame(height: 14)

            Capsule().fill(swatch.primaryInk.color.opacity(0.28)).frame(width: compact ? 14 : 30, height: 3)
            Capsule().fill(swatch.primaryInk.color.opacity(0.18)).frame(width: compact ? 10 : 22, height: 3)
            Spacer(minLength: 0)
            Capsule()
                .fill(swatch.surface.color)
                .frame(width: compact ? 16 : 30, height: 10)
                .frame(maxWidth: .infinity, alignment: .trailing)
                .padding(.bottom, 6)
        }
        .padding(4)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(swatch.canvas.color)
    }
}

struct SettingsTextPreview: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let fontSize: Int

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 6) {
            Text(GoatL10n.sourceText("The quick brown fox jumps over the lazy dog.", locale: effectiveLocale))
                .font(.system(size: CGFloat(fontSize)))
                .foregroundStyle(palette.foreground.color)
            Text(GoatL10n.sourceText("Messages, labels, and headings scale with this size.", locale: effectiveLocale))
                .font(.system(size: CGFloat(max(10, fontSize - 2))))
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 4)
        .listRowBackground(palette.card.color)
    }
}

struct SettingsTerminalPreview: View {
    @Environment(\.goatPalette) private var palette
    let fontSize: Double

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            line(Text("→ ").foregroundStyle(palette.statusOnline.color) + Text("goat ").foregroundStyle(palette.focus.color) + Text("git:(").foregroundStyle(palette.attention.color) + Text("main").foregroundStyle(palette.danger.color) + Text(")").foregroundStyle(palette.attention.color) + Text(" ✗").foregroundStyle(palette.warning.color) + Text(" vpr dev").foregroundStyle(palette.terminalForeground.color))
            line(Text("VITE v7.1.1").foregroundStyle(palette.statusOnline.color) + Text(" ready in").foregroundStyle(palette.terminalMuted.color) + Text(" 1.24s").foregroundStyle(palette.terminalForeground.color))
            line(Text("→ ").foregroundStyle(palette.statusOnline.color) + Text("Local: ").foregroundStyle(palette.terminalMuted.color) + Text("http://127.0.0.1:5173/").underline().foregroundStyle(palette.focus.color))
            line(Text("✓ 85 passed").foregroundStyle(palette.statusOnline.color) + Text(" △ 2 warnings").foregroundStyle(palette.warning.color) + Text(" ✗ 0 failed").foregroundStyle(palette.danger.color))
            // Fix invisible " READY " pill: green badge fill with dark terminal canvas ink + trailing cursor ▏.
            HStack(spacing: 0) {
                Text(" READY ")
                    .font(.system(size: CGFloat(fontSize), weight: .semibold, design: .monospaced))
                    .foregroundStyle(palette.terminalCanvas.color)
                    .background(palette.statusOnline.color)
                    .clipShape(RoundedRectangle(cornerRadius: 2, style: .continuous))
                Text(" watching for changes")
                    .font(.system(size: CGFloat(fontSize), design: .monospaced))
                    .foregroundStyle(palette.terminalMuted.color)
                Text(" ▏")
                    .font(.system(size: CGFloat(fontSize), design: .monospaced))
                    .foregroundStyle(palette.terminalForeground.color)
            }
            .lineLimit(1)
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.terminalCanvas.color)
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .listRowBackground(palette.card.color)
    }

    private func line(_ text: Text) -> some View {
        text.font(.system(size: CGFloat(fontSize), design: .monospaced)).lineLimit(1)
    }
}

struct SettingsCodePreview: View {
    @Environment(\.goatPalette) private var palette
    let fontSize: Int
    let wordBreak: Bool

    var body: some View {
        Group {
            if wordBreak {
                codeLines
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    codeLines
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 4)
        .listRowBackground(palette.card.color)
    }

    private var codeLines: some View {
        VStack(alignment: .leading, spacing: 2) {
            codeRow(1, Text("function").foregroundStyle(palette.focus.color) + Text(" formatUser(user) {").foregroundStyle(palette.foreground.color))
            codeRow(2, Text("  ") + Text("return").foregroundStyle(palette.focus.color) + Text(" `${user.name} <${user.email}>` ").foregroundStyle(palette.foreground.color) + Text("// demonstrates how long lines behave").foregroundStyle(palette.foregroundMuted.color))
            codeRow(3, Text("}").foregroundStyle(palette.foreground.color))
        }
    }

    private func codeRow(_ number: Int, _ content: Text) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Text(String(number))
                .foregroundStyle(palette.iconMuted.color)
                .frame(width: 22, alignment: .trailing)
                .monospacedDigit()
            content
                .lineLimit(wordBreak ? nil : 1)
                .fixedSize(horizontal: !wordBreak, vertical: true)
        }
        .font(.system(size: CGFloat(fontSize), design: .monospaced))
    }
}
