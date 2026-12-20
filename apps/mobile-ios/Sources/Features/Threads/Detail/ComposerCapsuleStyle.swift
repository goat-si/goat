import SwiftUI
import UniformTypeIdentifiers

/// Pure visual specification for the RN-exact floating composer capsule (`MOBILE_COMPOSER`),
/// keeping every surface hex, border opacity, radius, and opaque disabled contrast ratio testable.
///
/// The capsule renders as native Liquid Glass on iOS 26+ (`ComposerCapsuleMaterial.liquidGlass`) and as a
/// frosted glass plate elsewhere: `.ultraThinMaterial` under a `surface` wash at `glassSurfaceWashOpacity`
/// (the RN `--color-glass-surface` alpha), a 1pt specular rim fading from `specularHighlight` to `border`,
/// and the RN `GlassSurface` L3 floating shadow (radius 16, y 8, 0.08 light / 0.36 dark).
public struct ComposerCapsuleStyle: Sendable, Equatable {
    public static let compactRowHeight: CGFloat = GoatTokens.Layout.minTouchTarget
    public static let verticalPadding: CGFloat = 2
    public static let actionCircleSize: CGFloat = 32
    public static let stopSquareSize: CGFloat = 11
    public static let stopSquareCornerRadius: CGFloat = 2.5
    public static let horizontalScreenInset: CGFloat = 12
    public static let expandedEditorHorizontalPadding: CGFloat = 14
    /// Single-line 16pt plain `TextField` with 8pt vertical padding measures ~36–39pt;
    /// crossing 48pt signals a real wrapped second line inside the compact slot.
    public static let multilineWrapHeightThreshold: CGFloat = 48
    /// Floor for every disabled Send/Stop CTA pair in Light and Dark (WCAG 2.2 token math, sRGB source-over).
    public static let minimumDisabledCTAContrast: Double = 5.3

    public let isDark: Bool
    public let cornerRadius: CGFloat
    public let surface: GoatHexColor
    /// Opaque floor the composer bar paints behind the capsule (`palette.screen`).
    public let backdrop: GoatHexColor
    /// Alpha of the `surface` wash laid over `.ultraThinMaterial` in the frosted fallback.
    public let glassSurfaceWashOpacity: Double
    public let border: GoatHexColor
    public let borderOpacity: Double
    /// Top colour of the frosted fallback's 1pt specular rim (fades to `border` at the bottom edge).
    public let specularHighlight: GoatHexColor
    public let specularHighlightOpacity: Double
    public let specularBorderWidth: CGFloat
    public let shadowOpacity: Double
    public let shadowRadius: CGFloat
    public let shadowYOffset: CGFloat
    public let sendEnabledBackground: GoatHexColor
    public let sendEnabledForeground: GoatHexColor
    public let sendDisabledBackground: GoatHexColor
    public let sendDisabledForeground: GoatHexColor
    public let stopBackground: GoatHexColor
    public let stopForeground: GoatHexColor
    public let stopPendingBackground: GoatHexColor

    /// The frosted fallback's tinted wash composited over the bar backdrop (sRGB source-over, material ignored),
    /// used to prove CTA contrast against what the eye actually sees behind the Send/Stop circle.
    public var frostedEffectiveSurface: GoatHexColor {
        func mix(_ top: UInt8, _ bottom: UInt8) -> UInt8 {
            let value = Double(top) * glassSurfaceWashOpacity + Double(bottom) * (1 - glassSurfaceWashOpacity)
            return UInt8(max(0, min(255, value.rounded())))
        }
        return GoatHexColor(
            red: mix(surface.red, backdrop.red),
            green: mix(surface.green, backdrop.green),
            blue: mix(surface.blue, backdrop.blue)
        )
    }

    public static func resolved(for palette: GoatColorPalette) -> ComposerCapsuleStyle {
        let isDark = palette.screen.relativeLuminance < 0.18
        let surface = isDark ? palette.groupedCard : palette.card
        return ComposerCapsuleStyle(
            isDark: isDark,
            cornerRadius: GoatTokens.Radius.composerCompact,
            surface: surface,
            backdrop: palette.screen,
            glassSurfaceWashOpacity: 0.74,
            border: palette.border,
            borderOpacity: isDark ? 0.68 : 0.85,
            specularHighlight: isDark ? palette.foreground : palette.card,
            specularHighlightOpacity: isDark ? 0.16 : 0.90,
            specularBorderWidth: GoatTokens.Layout.borderWidth,
            shadowOpacity: isDark ? 0.36 : 0.08,
            shadowRadius: 16,
            shadowYOffset: 8,
            sendEnabledBackground: palette.primary,
            sendEnabledForeground: palette.primaryForeground,
            sendDisabledBackground: palette.iconMuted,
            sendDisabledForeground: palette.primaryForeground,
            stopBackground: palette.primary,
            stopForeground: palette.primaryForeground,
            stopPendingBackground: palette.iconMuted
        )
    }
}

/// How the floating composer capsule is materialized on the running OS.
public enum ComposerCapsuleMaterial: Sendable, Equatable {
    /// iOS 26+: Apple's native SwiftUI Liquid Glass, `.glassEffect(.regular.interactive(), in:)`
    /// (the system adapts it for Reduce Transparency and Increase Contrast itself).
    case liquidGlass
    /// Pre-iOS 26 and macOS: `.ultraThinMaterial` + surface wash + specular rim + L3 floating shadow.
    case frostedFallback
    /// Pre-iOS 26 and macOS with Reduce Transparency on: opaque `surface` plate, plain border, same shadow.
    case opaqueReducedTransparency

    public static func resolve(supportsNativeLiquidGlass: Bool, reduceTransparency: Bool) -> ComposerCapsuleMaterial {
        if supportsNativeLiquidGlass { return .liquidGlass }
        return reduceTransparency ? .opaqueReducedTransparency : .frostedFallback
    }

    /// Whether this OS ships SwiftUI `glassEffect(_:in:)` for the capsule (iOS 26+ only; macOS stays frosted).
    public static var platformSupportsNativeLiquidGlass: Bool {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            return true
        }
        #endif
        return false
    }

    public static func current(reduceTransparency: Bool) -> ComposerCapsuleMaterial {
        resolve(supportsNativeLiquidGlass: platformSupportsNativeLiquidGlass, reduceTransparency: reduceTransparency)
    }
}

/// Paints the composer capsule's glass for the resolved `ComposerCapsuleMaterial`, keeping the exact `27pt`
/// continuous silhouette. The fallback shadow sits on the glass plate only, so the TextField glyphs and icons
/// never cast shadows through the translucent surface.
struct ComposerCapsuleGlassBackground: ViewModifier {
    let style: ComposerCapsuleStyle
    let material: ComposerCapsuleMaterial

    @ViewBuilder
    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: style.cornerRadius, style: .continuous)
        #if os(iOS)
        if material == .liquidGlass, #available(iOS 26.0, *) {
            content
                .clipShape(shape)
                .glassEffect(.regular.interactive(), in: shape)
        } else {
            fallback(content: content, shape: shape)
        }
        #else
        fallback(content: content, shape: shape)
        #endif
    }

    private func fallback(content: Content, shape: RoundedRectangle) -> some View {
        let isOpaque = material == .opaqueReducedTransparency
        return content
            .clipShape(shape)
            .background {
                shape
                    .fill(style.surface.color.opacity(isOpaque ? 1 : style.glassSurfaceWashOpacity))
                    .background(.ultraThinMaterial, in: shape)
                    .shadow(
                        color: Color.black.opacity(style.shadowOpacity),
                        radius: style.shadowRadius,
                        x: 0,
                        y: style.shadowYOffset
                    )
            }
            .overlay {
                shape.strokeBorder(
                    LinearGradient(
                        colors: [
                            isOpaque
                                ? style.border.color.opacity(style.borderOpacity)
                                : style.specularHighlight.color.opacity(style.specularHighlightOpacity),
                            style.border.color.opacity(style.borderOpacity),
                        ],
                        startPoint: .top,
                        endPoint: .bottom
                    ),
                    lineWidth: style.specularBorderWidth
                )
            }
    }
}

/// Custom button style preserving 100% opaque disabled styling (preventing SwiftUI `.plain`
/// disabled opacity attenuation from eroding the >= 5.3:1 opaque disabled Send CTA contrast).
struct OpaqueComposerActionButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .opacity(configuration.isPressed ? 0.72 : 1.0)
    }
}

/// Groups the composer's floating glass (capsule plus its neighbours) so iOS 26 Liquid Glass shapes sample and
/// blend as one surface (charter section 2: `.glassEffect` inside `GlassEffectContainer`). Pass-through elsewhere.
struct ComposerGlassContainer<Content: View>: View {
    let material: ComposerCapsuleMaterial
    @ViewBuilder let content: () -> Content

    var body: some View {
        #if os(iOS)
        if material == .liquidGlass, #available(iOS 26.0, *) {
            GlassEffectContainer(spacing: 8) {
                content()
            }
        } else {
            content()
        }
        #else
        content()
        #endif
    }
}
