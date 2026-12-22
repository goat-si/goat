import SwiftUI

/// Point sizes for text that has a fixed design size, scaled the way RN scales it: the system text size times
/// Settings > Appearance > Text size over 16 (`apps/mobile/src/features/threads/ThreadFeed.tsx:176-185`), never below
/// the 12 pt reading floor (`INV-07`).
public struct GoatDynamicTypeMetrics: Equatable, Sendable {
    /// The largest system text size. The two settings multiply, so without this limit body text could reach 69 pt.
    public static let maximumScale = GoatTypography.scaleFactor(for: .accessibility5)
    public let scale: CGFloat

    public init(dynamicTypeSize: DynamicTypeSize, inAppBaseSize: Int? = nil) {
        let inApp = inAppBaseSize.map { CGFloat($0) / CGFloat(SettingsAppearanceMath.defaultBase) } ?? 1
        scale = min(Self.maximumScale, GoatTypography.scaleFactor(for: dynamicTypeSize) * inApp)
    }

    /// The scaled size, to the nearest half point.
    public func pointSize(_ designSize: CGFloat) -> CGFloat {
        GoatTypography.clampedPointSize((designSize * scale * 2).rounded() / 2)
    }

    /// True once text is so large that a one-line label would lose most of its words.
    public var wrapsSingleLineLabels: Bool { scale > 1.4 }

    /// Line spacing that keeps its proportion to text of `designSize`.
    public func lineSpacing(_ designSpacing: CGFloat, for designSize: CGFloat) -> CGFloat {
        designSpacing * pointSize(designSize) / designSize
    }
}

private struct GoatScaledFontModifier: ViewModifier {
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let size: CGFloat
    let weight: Font.Weight
    let design: Font.Design

    func body(content: Content) -> some View {
        let metrics = GoatReadingPreferences.shared.metrics(for: dynamicTypeSize)
        content.font(.system(size: metrics.pointSize(size), weight: weight, design: design))
    }
}

private struct GoatSingleLineLabelModifier: ViewModifier {
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    func body(content: Content) -> some View {
        content.lineLimit(GoatReadingPreferences.shared.metrics(for: dynamicTypeSize).wrapsSingleLineLabels ? 3 : 1)
    }
}

public extension View {
    /// One line, or up to three at the accessibility text sizes.
    func goatSingleLineLabel() -> some View { modifier(GoatSingleLineLabelModifier()) }

    /// A system font of a fixed design size that follows Dynamic Type and Settings > Appearance > Text size.
    func goatScaledFont(size: CGFloat, weight: Font.Weight = .regular, design: Font.Design = .default) -> some View {
        modifier(GoatScaledFontModifier(size: size, weight: weight, design: design))
    }
}
