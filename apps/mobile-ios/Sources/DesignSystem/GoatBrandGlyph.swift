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
