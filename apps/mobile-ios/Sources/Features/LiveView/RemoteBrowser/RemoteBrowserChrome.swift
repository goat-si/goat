import SwiftUI

// Floating chrome for the remote browser screen (Native Port Charter, Look): iOS 26 Liquid Glass inside a
// GlassEffectContainer; below iOS 26 and in headless renders an ultra-thin material with a hairline rim and a
// 16 pt / y 8 shadow. The live picture and the status text stay opaque.

public extension EnvironmentValues {
    /// Set by headless snapshot renders (ImageRenderer cannot draw Liquid Glass) to force the material fallback.
    @Entry var remoteBrowserHeadlessRender = false
}

/// Groups floating glass shapes so they blend and morph together on iOS 26.
struct RemoteBrowserGlassGroup<Content: View>: View {
    @Environment(\.remoteBrowserHeadlessRender) private var headless
    let spacing: CGFloat
    @ViewBuilder let content: () -> Content

    var body: some View {
        if !headless, #available(iOS 26.0, macOS 26.0, *) {
            GlassEffectContainer(spacing: spacing) { content() }
        } else {
            content()
        }
    }
}

private struct RemoteBrowserFloatingChrome<S: Shape>: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.remoteBrowserHeadlessRender) private var headless
    let shape: S

    func body(content: Content) -> some View {
        if !headless, #available(iOS 26.0, macOS 26.0, *) {
            content.glassEffect(.regular.interactive(), in: shape)
        } else {
            content
                .background(.ultraThinMaterial, in: shape)
                .overlay(shape.stroke(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                .shadow(color: .black.opacity(0.14), radius: 16, x: 0, y: 8)
        }
    }
}

extension View {
    func remoteBrowserFloatingChrome<S: Shape>(_ shape: S) -> some View {
        modifier(RemoteBrowserFloatingChrome(shape: shape))
    }
}

/// A 44 pt glyph button; floating buttons get the glass circle, dock buttons stay plain inside the glass dock.
struct RemoteBrowserIconButton: View {
    @Environment(\.goatPalette) private var palette
    let symbol: String
    let label: String
    var isEnabled = true
    var floating = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            glyph
        }
        .buttonStyle(.plain)
        .disabled(!isEnabled)
        .accessibilityLabel(label)
    }

    @ViewBuilder
    private var glyph: some View {
        let image = Image(systemName: symbol)
            .font(.body.weight(.medium))
            .foregroundStyle(palette.icon.color)
            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            .contentShape(Circle())
            .opacity(isEnabled ? 1 : 0.35)
        if floating {
            image.remoteBrowserFloatingChrome(Circle())
        } else {
            image
        }
    }
}
