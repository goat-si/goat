import SwiftUI

// Floating chrome only (native port charter section 2). Lists, diff rows, cards and sheet
// bodies stay opaque. Headless renders set reviewForceMaterialFallback to draw the material path.

private struct ReviewForceMaterialFallbackKey: EnvironmentKey {
    static let defaultValue = false
}

public extension EnvironmentValues {
    var reviewForceMaterialFallback: Bool {
        get { self[ReviewForceMaterialFallbackKey.self] }
        set { self[ReviewForceMaterialFallbackKey.self] = newValue }
    }
}

extension View {
    func reviewFloatingGlass(cornerRadius: CGFloat) -> some View {
        modifier(ReviewFloatingGlassModifier(cornerRadius: cornerRadius))
    }
}

private struct ReviewFloatingGlassModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.reviewForceMaterialFallback) private var forceMaterialFallback
    var cornerRadius: CGFloat

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        if forceMaterialFallback {
            materialFallback(content, shape: shape)
        } else {
            liquidGlass(content, shape: shape)
        }
    }

    @ViewBuilder
    private func liquidGlass(_ content: Content, shape: RoundedRectangle) -> some View {
        if #available(iOS 26.0, macOS 26.0, *) {
            GlassEffectContainer {
                content.glassEffect(.regular, in: shape)
            }
        } else {
            materialFallback(content, shape: shape)
        }
    }

    private func materialFallback(_ content: Content, shape: RoundedRectangle) -> some View {
        content
            .background(.ultraThinMaterial, in: shape)
            .overlay {
                shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
            }
            .compositingGroup()
            .shadow(color: palette.foreground.color.opacity(0.12), radius: 16, x: 0, y: 8)
    }
}
