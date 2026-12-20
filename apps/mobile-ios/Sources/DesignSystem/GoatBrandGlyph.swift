import SwiftUI

/// Custom vector GOAT head glyph translated directly from `GOAT_BOT_HEAD_PATH` (`viewBox 2 2 20 20`)
/// in `packages/goat2-client/src/shared/botFaceHead.ts:43-51`.
///
/// Renders cleanly at tab-bar (`20-24pt`) and roster scales in theme-relative ink (zero emoji).
public struct GoatGlyphShape: Shape {
    public init() {}

    public func path(in rect: CGRect) -> Path {
        // Source viewBox is (x: 2, y: 2, width: 20, height: 20).
        let scale = min(rect.width, rect.height) / 20.0
        let xOffset = rect.minX + (rect.width - 20.0 * scale) / 2.0
        let yOffset = rect.minY + (rect.height - 20.0 * scale) / 2.0

        func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: xOffset + (x - 2.0) * scale, y: yOffset + (y - 2.0) * scale)
        }

        var path = Path()

        // Face oval: M5.5 13 a6.5 7.1 0 1 1 13 0 a6.5 7.1 0 1 1 -13 0 Z (center 12, 13; rx 6.5, ry 7.1)
        let faceRect = CGRect(
            x: xOffset + (5.5 - 2.0) * scale,
            y: yOffset + (5.9 - 2.0) * scale,
            width: 13.0 * scale,
            height: 14.2 * scale
        )
        path.addEllipse(in: faceRect)

        // Left ear
        path.move(to: pt(6.2, 10.4))
        path.addCurve(to: pt(4.0, 12.4), control1: pt(5.7, 11.2), control2: pt(4.9, 12.1))
        path.addCurve(to: pt(2.75, 11.9), control1: pt(3.5, 12.55), control2: pt(2.95, 12.4))
        path.addCurve(to: pt(3.1, 10.0), control1: pt(2.55, 11.4), control2: pt(2.75, 10.6))
        path.addCurve(to: pt(6.0, 7.6), control1: pt(3.7, 9.0), control2: pt(4.9, 8.1))
        path.addCurve(to: pt(8.6, 7.1), control1: pt(6.8, 7.25), control2: pt(7.6, 7.05))
        path.closeSubpath()

        // Right ear
        path.move(to: pt(15.4, 7.1))
        path.addCurve(to: pt(18.0, 7.6), control1: pt(16.4, 7.05), control2: pt(17.2, 7.25))
        path.addCurve(to: pt(20.9, 10.0), control1: pt(19.1, 8.1), control2: pt(20.3, 9.0))
        path.addCurve(to: pt(21.25, 11.9), control1: pt(21.25, 10.6), control2: pt(21.45, 11.4))
        path.addCurve(to: pt(20.0, 12.4), control1: pt(21.05, 12.4), control2: pt(20.5, 12.55))
        path.addCurve(to: pt(17.8, 10.4), control1: pt(19.1, 12.1), control2: pt(18.3, 11.2))
        path.closeSubpath()

        // Left horn
        path.move(to: pt(8.3, 7.8))
        path.addCurve(to: pt(9.0, 3.6), control1: pt(8.1, 6.2), control2: pt(8.3, 4.7))
        path.addCurve(to: pt(10.9, 6.9), control1: pt(9.8, 4.5), control2: pt(10.5, 5.6))
        path.closeSubpath()

        // Right horn
        path.move(to: pt(13.1, 6.9))
        path.addCurve(to: pt(15.0, 3.6), control1: pt(13.5, 5.6), control2: pt(14.2, 4.5))
        path.addCurve(to: pt(15.7, 7.8), control1: pt(15.7, 4.7), control2: pt(15.9, 6.2))
        path.closeSubpath()

        return path
    }
}

/// Renders the flat GOAT head mark with cut-out eyes in `eyeColor`.
public struct GoatBotGlyphView: View {
    public let size: CGFloat
    public let inkColor: Color
    public let eyeColor: Color

    public init(size: CGFloat = 20, inkColor: Color, eyeColor: Color) {
        self.size = size
        self.inkColor = inkColor
        self.eyeColor = eyeColor
    }

    public var body: some View {
        ZStack {
            GoatGlyphShape()
                .fill(inkColor)
            HStack(spacing: size * 0.14) {
                Capsule()
                    .fill(eyeColor)
                    .frame(width: max(1.5, size * 0.1), height: max(3.0, size * 0.2))
                Capsule()
                    .fill(eyeColor)
                    .frame(width: max(1.5, size * 0.1), height: max(3.0, size * 0.2))
            }
            .offset(y: size * 0.08)
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// Exact GOAT brand horns silhouette from `GOAT_MARK_HORNS_PATH` (`packages/goat2-client/src/shared/goatMark.ts`,
/// ink box `x: 2, y: 6.2, width: 20, height: 11.6`) used in `CompactBrandTitle` (`Threads` header lockup).
public struct GoatWordmarkHornsShape: Shape {
    public static let inkBox = CGRect(x: 2.0, y: 6.2, width: 20.0, height: 11.6)

    public init() {}

    public func path(in rect: CGRect) -> Path {
        let box = Self.inkBox
        let scale = min(rect.width / box.width, rect.height / box.height)
        let xOffset = rect.minX + (rect.width - box.width * scale) / 2.0
        let yOffset = rect.minY + (rect.height - box.height * scale) / 2.0

        func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: xOffset + (x - box.minX) * scale, y: yOffset + (y - box.minY) * scale)
        }

        var path = Path()

        // Left crescent horn:
        // M 2.809 13.261 A 4.65 4.65 0 0 1 11.1 9.054 L 9.397 11.233 A 3.45 3.45 0 0 0 2.809 13.261 Z
        path.move(to: pt(2.809, 13.261))
        path.addArc(
            center: pt(7.0053, 11.2577),
            radius: 4.65 * scale,
            startAngle: .degrees(154.480),
            endAngle: .degrees(-28.288),
            clockwise: false
        )
        path.addLine(to: pt(9.397, 11.233))
        path.addArc(
            center: pt(6.1485, 12.3947),
            radius: 3.45 * scale,
            startAngle: .degrees(-19.677),
            endAngle: .degrees(165.457),
            clockwise: true
        )
        path.closeSubpath()

        // Right crescent horn:
        // M 21.191 13.261 A 4.65 4.65 0 0 0 12.9 9.054 L 14.603 11.233 A 3.45 3.45 0 0 1 21.191 13.261 Z
        path.move(to: pt(21.191, 13.261))
        path.addArc(
            center: pt(16.9947, 11.2577),
            radius: 4.65 * scale,
            startAngle: .degrees(25.520),
            endAngle: .degrees(-151.712),
            clockwise: true
        )
        path.addLine(to: pt(14.603, 11.233))
        path.addArc(
            center: pt(17.8515, 12.3947),
            radius: 3.45 * scale,
            startAngle: .degrees(-160.323),
            endAngle: .degrees(14.543),
            clockwise: false
        )
        path.closeSubpath()

        return path
    }
}

/// Exact GOAT brand upward peak stroke from `GOAT_MARK_PEAK_PATH` (`packages/goat2-client/src/shared/goatMark.ts`).
public struct GoatWordmarkPeakShape: Shape {
    public init() {}

    public func path(in rect: CGRect) -> Path {
        let box = GoatWordmarkHornsShape.inkBox
        let scale = min(rect.width / box.width, rect.height / box.height)
        let xOffset = rect.minX + (rect.width - box.width * scale) / 2.0
        let yOffset = rect.minY + (rect.height - box.height * scale) / 2.0

        func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: xOffset + (x - box.minX) * scale, y: yOffset + (y - box.minY) * scale)
        }

        var path = Path()
        path.move(to: pt(7.814, 16.508))
        path.addLine(to: pt(12.0, 11.15))
        path.addLine(to: pt(16.186, 16.508))
        return path
    }
}

/// RN `GoatWordmark` (`apps/mobile/src/components/GoatWordmark.tsx`): horns + peak mark on the `20 x 11.6` ink box.
public struct GoatWordmarkView: View {
    public let height: CGFloat
    public let color: Color

    public init(height: CGFloat = 15, color: Color) {
        self.height = height
        self.color = color
    }

    public var body: some View {
        let box = GoatWordmarkHornsShape.inkBox
        let width = height * (box.width / box.height)
        let scale = height / box.height
        ZStack {
            GoatWordmarkHornsShape()
                .fill(color)
            GoatWordmarkHornsShape()
                .stroke(color, style: StrokeStyle(lineWidth: 0.6 * scale, lineJoin: .round))
            GoatWordmarkPeakShape()
                .stroke(color, style: StrokeStyle(lineWidth: 2.3 * scale, lineCap: .round, lineJoin: .round))
        }
        .frame(width: width, height: height)
        .accessibilityHidden(true)
    }
}

/// RN `BrandChannelPill` (`apps/mobile/src/components/BrandChannelPill.tsx`): shows `"DEV"` beside the Threads
/// wordmark in dev builds and stays hidden on release builds.
public struct GoatBrandChannelPill: View {
    @Environment(\.goatPalette) private var palette
    public let channel: GoatPenChannel

    public init(channel: GoatPenChannel) {
        self.channel = channel
    }

    /// The visible pill label, or `nil` for release builds (matches RN `BRAND_CHANNEL_LABEL`).
    public static func label(for channel: GoatPenChannel) -> String? {
        switch channel {
        case .dev: return "DEV"
        case .release: return nil
        }
    }

    public var body: some View {
        if let label = Self.label(for: channel) {
            let isDark = palette.screen.relativeLuminance < 0.5
            let surface = isDark ? GoatHexColor(hex: 0x1D2A3A).color : GoatHexColor(hex: 0xE4EEF9).color
            let ink = isDark ? GoatHexColor(hex: 0x83C1FF).color : GoatHexColor(hex: 0x115EA6).color
            Text(label)
                .font(.system(size: 10, weight: .bold))
                .tracking(0.9)
                .foregroundStyle(ink)
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(surface, in: Capsule())
                .accessibilityHidden(true)
        }
    }
}
