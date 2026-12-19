import SwiftUI

struct SettingsSchemePreview: View {
    @Environment(\.goatPalette) private var palette
    let mode: SettingsThemeMode
    let light: GoatThemePaletteID
    let dark: GoatThemePaletteID

    var body: some View {
        ZStack(alignment: .bottom) {
            RoundedRectangle(cornerRadius: 12)
                .fill(palette.groupedCard.color)
                .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(palette.border.color, lineWidth: 1) }
            HStack(spacing: 0) {
                if mode != .dark {
                    pane(light.previewSwatch(for: .light), compact: mode == .system)
                }
                if mode != .light {
                    pane(dark.previewSwatch(for: .dark), compact: mode == .system)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .padding(3)
            Capsule().fill(palette.foregroundMuted.color).frame(width: 16, height: 3).padding(.bottom, 5)
        }
        .frame(width: 56, height: 88)
        .accessibilityHidden(true)
    }

    private func pane(_ swatch: GoatThemePreviewSwatch, compact: Bool) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Capsule().fill(swatch.accent.color).frame(width: compact ? 8 : 14, height: 3)
            Capsule().fill(swatch.primaryInk.color.opacity(0.35)).frame(height: 3)
            Spacer(minLength: 0)
            Capsule().fill(swatch.surface.color).frame(width: compact ? 16 : 28, height: 8).frame(maxWidth: .infinity, alignment: .trailing)
        }
        .padding(4)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(swatch.canvas.color)
    }
}

struct SettingsTextPreview: View {
    @Environment(\.goatPalette) private var palette
    let fontSize: Int

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("The quick brown fox jumps over the lazy dog.")
                .font(.system(size: CGFloat(fontSize)))
                .foregroundStyle(palette.foreground.color)
            Text("Messages, labels, and headings scale with this size.")
                .font(.system(size: CGFloat(max(10, fontSize - 2))))
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .listRowBackground(palette.groupedCard.color)
    }
}

struct SettingsTerminalPreview: View {
    @Environment(\.goatPalette) private var palette
    let fontSize: Double

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            line(Text("→ ").foregroundStyle(palette.statusOnline.color) + Text("goat ").foregroundStyle(palette.focus.color) + Text("git:(").foregroundStyle(palette.attention.color) + Text("main").foregroundStyle(palette.danger.color) + Text(")").foregroundStyle(palette.attention.color) + Text(" ✗").foregroundStyle(palette.warning.color) + Text(" vpr dev").foregroundStyle(palette.terminalForeground.color))
            line(Text("VITE v7.1.1").foregroundStyle(palette.statusOnline.color) + Text(" ready in").foregroundStyle(palette.terminalMuted.color) + Text(" 1.24s").foregroundStyle(palette.terminalForeground.color))
            line(Text("→ ").foregroundStyle(palette.statusOnline.color) + Text("Local: ").foregroundStyle(palette.terminalMuted.color) + Text("http://127.0.0.1:5173/").underline().foregroundStyle(palette.focus.color))
            line(Text("✓ 85 passed").foregroundStyle(palette.statusOnline.color) + Text(" △ 2 warnings").foregroundStyle(palette.warning.color) + Text(" ✗ 0 failed").foregroundStyle(palette.danger.color))
            line(Text(" READY ").foregroundStyle(palette.terminalCanvas.color) + Text(" watching for changes").foregroundStyle(palette.terminalMuted.color))
        }
        .padding(8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.terminalCanvas.color)
        .listRowBackground(palette.terminalCanvas.color)
    }

    private func line(_ text: Text) -> some View {
        text.font(.system(size: CGFloat(fontSize), design: .monospaced)).lineLimit(1)
    }
}

struct SettingsCodePreview: View {
    @Environment(\.goatPalette) private var palette
    let fontSize: Int
    let wordBreak: Bool
    private let lines = [
        "function formatUser(user) {",
        "  return `${user.name} <${user.email}>` // demonstrates how long lines behave",
        "}",
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(lines.enumerated()), id: \.offset) { index, line in
                HStack(alignment: .top, spacing: 8) {
                    Text(String(index + 1))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: 16, alignment: .trailing)
                    Text(line)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(wordBreak ? nil : 1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .font(.system(size: CGFloat(fontSize), design: .monospaced))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .listRowBackground(palette.groupedCard.color)
    }
}

