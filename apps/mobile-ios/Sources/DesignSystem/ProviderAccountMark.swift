import SwiftUI

/// The brand mark of a provider account with its colour in the bottom right corner (`ProviderInstanceIcon.tsx`).
/// The dot is drawn exactly when the account has a colour. Its ring takes the colour of the surface behind the mark.
struct ProviderAccountMark: View {
    @Environment(\.goatPalette) private var palette
    let kind: GoatProviderKind
    var accentColor: String?
    var size: CGFloat = 16
    /// The surface the mark sits on; the sheet colour when nil.
    var surface: Color?

    static let ringWidth: CGFloat = 1.5
    static func dotSize(for size: CGFloat) -> CGFloat { max(6, (size * 0.42).rounded()) }
    var accent: GoatHexColor? { ProviderAccentPalette.parse(accentColor) }

    var body: some View {
        GoatProviderGlyph(kind: kind, size: size, renderingMode: .monochrome, decorative: true)
            .foregroundStyle(palette.icon.color)
            .overlay(alignment: .bottomTrailing) {
                if let accent {
                    let dot = Self.dotSize(for: size)
                    Circle()
                        .fill(accent.color)
                        .frame(width: dot, height: dot)
                        .padding(Self.ringWidth)
                        .background(Circle().fill(surface ?? palette.sheet.color))
                        .offset(x: dot * 0.45, y: dot * 0.45)
                        .accessibilityHidden(true)
                }
            }
    }
}

/// A round colour dot used beside an account's name.
struct ProviderAccentDot: View {
    let accentColor: String?
    var size: CGFloat = 7

    var body: some View {
        if let accent = ProviderAccentPalette.parse(accentColor) {
            Circle().fill(accent.color).frame(width: size, height: size).accessibilityHidden(true)
        }
    }
}
