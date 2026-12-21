import SwiftUI

/// Glass for floating chrome only (Muse dock, account menu popover, header action circle, floating pills).
/// Content lists, prose, Inbox cards and Settings sections stay opaque.
///
/// - iOS 26 and later: Apple's native Liquid Glass (`glassEffect`, grouped by `WorkspaceGlassGroup`).
/// - Earlier iOS, macOS SwiftPM and image renders: frosted material under a theme tint, a thin top
///   highlight and RN `GlassSurface`'s L3 shadow (`shadowRadius: 16`, `y: 8`, `0.08` light / `0.36` dark).
public enum WorkspaceGlassChrome {
    /// RN `GlassSurface` fallback shadow opacity (`GlassSurface.tsx`: `isDarkMode ? 0.36 : 0.08`).
    public static func shadowOpacity(for palette: GoatColorPalette) -> Double {
        RNWorkspaceSurfaces.isDark(palette) ? 0.36 : 0.08
    }

    public static let shadowRadius: CGFloat = 16
    public static let shadowYOffset: CGFloat = 8

    /// Tint of the dock's Liquid Glass: RN's dock is an opaque `bg-card` panel (`WorkspaceMuseDock.tsx:193-195`),
    /// so the glass is tinted with the card colour strongly enough that content behind it stays unreadable and
    /// the dock reads the same over an empty list and over scrolling cards.
    public static func dockTint(for palette: GoatColorPalette) -> Color {
        palette.card.color.opacity(RNWorkspaceSurfaces.isDark(palette) ? 0.72 : 0.74)
    }

    /// High-opacity card tint for floating popovers (`AccountMenuPopover`) so rows underneath stay cleanly masked
    /// (`DESIGN.md` opaque-default overlays; RN `GlassSurface className="border border-border bg-card"`).
    /// Respects all 6 curated dark palettes via `palette.groupedCard` while keeping Light mode crisp white.
    public static func popoverTint(for palette: GoatColorPalette) -> Color {
        let isDark = RNWorkspaceSurfaces.isDark(palette)
        let surface = isDark ? palette.groupedCard.color : GoatHexColor(hex: 0xFFFFFF).color
        return surface.opacity(isDark ? 0.94 : 0.96)
    }

    /// Theme tint laid over the frosted material so labels keep their contrast on any content.
    public static func fallbackTint(for palette: GoatColorPalette) -> Color {
        palette.card.color.opacity(RNWorkspaceSurfaces.isDark(palette) ? 0.72 : 0.74)
    }

    /// Thin specular rim: brighter along the top edge, fading toward the bottom.
    public static func highlight(for palette: GoatColorPalette) -> LinearGradient {
        let isDark = RNWorkspaceSurfaces.isDark(palette)
        return LinearGradient(
            colors: [
                Color.white.opacity(isDark ? 0.22 : 0.9),
                Color.white.opacity(isDark ? 0.04 : 0.25),
            ],
            startPoint: .top,
            endPoint: .bottom
        )
    }
}

/// Groups neighbouring glass shapes so iOS 26 renders and morphs them together.
public struct WorkspaceGlassGroup<Content: View>: View {
    private let spacing: CGFloat?
    private let content: () -> Content

    public init(spacing: CGFloat? = nil, @ViewBuilder content: @escaping () -> Content) {
        self.spacing = spacing
        self.content = content
    }

    public var body: some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            GlassEffectContainer(spacing: spacing) {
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

extension View {
    /// Floating glass surface for chrome that sits above content.
    /// `interactive` marks tappable pills and buttons (iOS 26 `.regular.interactive()`).
    /// `tint` and `hairline` apply a high-opacity surface tint and RN's `border-border` hairline (dock and floating popovers).
    @ViewBuilder
    public func workspaceFloatingGlass<S: InsettableShape>(
        _ palette: GoatColorPalette,
        in shape: S,
        interactive: Bool = false,
        elevated: Bool = true,
        tint: Color? = nil,
        hairline: Bool = false
    ) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            let glass: Glass = interactive ? .regular.interactive() : .regular
            self
                .glassEffect(tint.map { glass.tint($0) } ?? glass, in: shape)
                .overlay {
                    if hairline {
                        shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            .allowsHitTesting(false)
                    }
                }
                .shadow(
                    color: Color.black.opacity(elevated ? WorkspaceGlassChrome.shadowOpacity(for: palette) : 0),
                    radius: elevated ? WorkspaceGlassChrome.shadowRadius : 0,
                    x: 0,
                    y: elevated ? WorkspaceGlassChrome.shadowYOffset : 0
                )
        } else {
            modifier(WorkspaceFrostedGlassFallback(palette: palette, shape: shape, elevated: elevated, tint: tint))
        }
        #else
        modifier(WorkspaceFrostedGlassFallback(palette: palette, shape: shape, elevated: elevated, tint: tint))
        #endif
    }
}

/// Frosted look used where native Liquid Glass is unavailable.
private struct WorkspaceFrostedGlassFallback<S: InsettableShape>: ViewModifier {
    let palette: GoatColorPalette
    let shape: S
    let elevated: Bool
    let tint: Color?

    func body(content: Content) -> some View {
        content
            .background {
                ZStack {
                    shape.fill(.ultraThinMaterial)
                    shape.fill(tint ?? WorkspaceGlassChrome.fallbackTint(for: palette))
                }
            }
            .clipShape(shape)
            .overlay {
                shape.strokeBorder(palette.border.color.opacity(0.85), lineWidth: GoatTokens.Layout.borderWidth)
            }
            .overlay {
                shape
                    .inset(by: GoatTokens.Layout.borderWidth)
                    .strokeBorder(WorkspaceGlassChrome.highlight(for: palette), lineWidth: 0.75)
                    .allowsHitTesting(false)
            }
            .compositingGroup()
            .shadow(
                color: Color.black.opacity(elevated ? WorkspaceGlassChrome.shadowOpacity(for: palette) : 0),
                radius: elevated ? WorkspaceGlassChrome.shadowRadius : 0,
                x: 0,
                y: elevated ? WorkspaceGlassChrome.shadowYOffset : 0
            )
    }
}
