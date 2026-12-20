import SwiftUI

/// Bespoke 24×24 vector surface-use icons matching RN `apps/mobile/src/components/ui/SurfaceUseIcons.tsx`
/// (`ComputerUseIcon`, `BrowserUseIcon`, `PhoneUseIcon`) for the `@` capabilities popover and work-log rows.
public enum ComposerSurfaceUseKind: String, Sendable, Equatable, Hashable, CaseIterable {
    case computer
    case browser
    case phone

    /// Resolves a bespoke surface icon from an explicit `"surface:<kind>"` symbol token or a known
    /// capability/category row id (RN `ComposerCommandPopover.tsx:307-331`).
    public static func resolve(symbol: String, rowID: String) -> ComposerSurfaceUseKind? {
        switch symbol {
        case "surface:computer": return .computer
        case "surface:browser": return .browser
        case "surface:phone": return .phone
        default: break
        }
        if rowID == "capability:browser" { return .browser }
        if rowID == "capability:phone" { return .phone }
        if rowID == "capability:computer" || rowID == "capability:computer-use" || rowID == "category:app" {
            return .computer
        }
        return nil
    }
}

/// Crisp SwiftUI vector rendering of RN `SurfaceUseIcons.tsx` (24×24 viewBox, 0.09 fill tint, 1.75pt strokes).
public struct ComposerSurfaceUseIconView: View {
    public let kind: ComposerSurfaceUseKind
    public let size: CGFloat
    public let color: Color

    public init(kind: ComposerSurfaceUseKind, size: CGFloat = 15, color: Color) {
        self.kind = kind
        self.size = size
        self.color = color
    }

    public var body: some View {
        let scale = size / 24
        ZStack {
            switch kind {
            case .computer:
                computerBody(scale: scale)
            case .browser:
                browserBody(scale: scale)
            case .phone:
                phoneBody(scale: scale)
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }

    @ViewBuilder
    private func computerBody(scale: CGFloat) -> some View {
        RoundedRectBox(x: 2.25, y: 3.25, width: 19.5, height: 13.25, cornerRadius: 3)
            .fill(color.opacity(0.09))
        RoundedRectBox(x: 2.25, y: 3.25, width: 19.5, height: 13.25, cornerRadius: 3)
            .stroke(color, style: StrokeStyle(lineWidth: 1.75 * scale, lineCap: .round, lineJoin: .round))
        ComputerStandAndCursorShape()
            .fill(color)
        ComputerBaseLineShape()
            .stroke(color, style: StrokeStyle(lineWidth: 1.75 * scale, lineCap: .round))
    }

    @ViewBuilder
    private func browserBody(scale: CGFloat) -> some View {
        RoundedRectBox(x: 2.5, y: 3.25, width: 19, height: 17.5, cornerRadius: 3)
            .fill(color.opacity(0.09))
        RoundedRectBox(x: 2.5, y: 3.25, width: 19, height: 17.5, cornerRadius: 3)
            .stroke(color, style: StrokeStyle(lineWidth: 1.75 * scale, lineCap: .round, lineJoin: .round))
        BrowserDividerShape()
            .stroke(color, style: StrokeStyle(lineWidth: 1.65 * scale))
        BrowserDotsShape()
            .fill(color)
        BrowserAddressBarShape()
            .stroke(color, style: StrokeStyle(lineWidth: 1.5 * scale, lineCap: .round))
        BrowserGlobeOuterShape()
            .stroke(color, style: StrokeStyle(lineWidth: 1.45 * scale))
        BrowserGlobeMeridianShape()
            .stroke(color, style: StrokeStyle(lineWidth: 1.3 * scale))
    }

    @ViewBuilder
    private func phoneBody(scale: CGFloat) -> some View {
        RoundedRectBox(x: 5.75, y: 2.25, width: 12.5, height: 19.5, cornerRadius: 3)
            .fill(color.opacity(0.09))
        RoundedRectBox(x: 5.75, y: 2.25, width: 12.5, height: 19.5, cornerRadius: 3)
            .stroke(color, style: StrokeStyle(lineWidth: 1.75 * scale, lineCap: .round, lineJoin: .round))
        PhoneSpeakerAndHomeShape()
            .stroke(color, style: StrokeStyle(lineWidth: 1.5 * scale, lineCap: .round))
        PhoneReticleRingShape()
            .stroke(color, style: StrokeStyle(lineWidth: 1.45 * scale))
        PhoneReticleDotShape()
            .fill(color)
    }
}

private struct RoundedRectBox: Shape {
    let x: CGFloat
    let y: CGFloat
    let width: CGFloat
    let height: CGFloat
    let cornerRadius: CGFloat

    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        let box = CGRect(x: rect.minX + x * s, y: rect.minY + y * s, width: width * s, height: height * s)
        return Path(roundedRect: box, cornerRadius: cornerRadius * s, style: .continuous)
    }
}

private struct ComputerStandAndCursorShape: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: rect.minX + x * s, y: rect.minY + y * s) }
        var path = Path()
        // Sculpted stand
        path.move(to: p(10.1, 16.5))
        path.addLine(to: p(10.1, 18.35))
        path.addCurve(to: p(8.0, 20.25), control1: p(10.1, 19.35), control2: p(9.2, 20.15))
        path.addLine(to: p(16.0, 20.25))
        path.addCurve(to: p(13.9, 18.35), control1: p(14.8, 20.15), control2: p(13.9, 19.35))
        path.addLine(to: p(13.9, 16.5))
        path.closeSubpath()
        // Poised agent cursor
        path.move(to: p(9.75, 6.8))
        path.addLine(to: p(15.1, 10.05))
        path.addCurve(to: p(14.95, 10.81), control1: p(15.42, 10.25), control2: p(15.32, 10.74))
        path.addLine(to: p(12.78, 11.22))
        path.addLine(to: p(13.68, 12.88))
        path.addCurve(to: p(13.41, 13.77), control1: p(13.85, 13.2), control2: p(13.73, 13.6))
        path.addCurve(to: p(12.52, 13.5), control1: p(13.09, 13.94), control2: p(12.69, 13.82))
        path.addLine(to: p(11.62, 11.84))
        path.addLine(to: p(10.16, 13.26))
        path.addCurve(to: p(9.45, 12.96), control1: p(9.89, 13.52), control2: p(9.45, 13.33))
        path.addLine(to: p(9.45, 7.16))
        path.addCurve(to: p(9.75, 6.8), control1: p(9.45, 6.82), control2: p(9.46, 6.62))
        path.closeSubpath()
        return path
    }
}

private struct ComputerBaseLineShape: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        var path = Path()
        path.move(to: CGPoint(x: rect.minX + 7.75 * s, y: rect.minY + 20.4 * s))
        path.addLine(to: CGPoint(x: rect.minX + 16.25 * s, y: rect.minY + 20.4 * s))
        return path
    }
}

private struct BrowserDividerShape: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        var path = Path()
        path.move(to: CGPoint(x: rect.minX + 2.5 * s, y: rect.minY + 8.25 * s))
        path.addLine(to: CGPoint(x: rect.minX + 21.5 * s, y: rect.minY + 8.25 * s))
        return path
    }
}

private struct BrowserDotsShape: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        var path = Path()
        for cx in [CGFloat(5.75), CGFloat(8.35)] {
            path.addEllipse(in: CGRect(x: rect.minX + (cx - 0.85) * s, y: rect.minY + (5.75 - 0.85) * s, width: 1.7 * s, height: 1.7 * s))
        }
        return path
    }
}

private struct BrowserAddressBarShape: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        var path = Path()
        path.move(to: CGPoint(x: rect.minX + 11.25 * s, y: rect.minY + 5.75 * s))
        path.addLine(to: CGPoint(x: rect.minX + 18.25 * s, y: rect.minY + 5.75 * s))
        return path
    }
}

private struct BrowserGlobeOuterShape: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        return Path(ellipseIn: CGRect(x: rect.minX + (12 - 3.75) * s, y: rect.minY + (14.4 - 3.75) * s, width: 7.5 * s, height: 7.5 * s))
    }
}

private struct BrowserGlobeMeridianShape: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        var path = Path()
        path.addEllipse(in: CGRect(x: rect.minX + (12 - 1.65) * s, y: rect.minY + (14.4 - 3.75) * s, width: 3.3 * s, height: 7.5 * s))
        path.move(to: CGPoint(x: rect.minX + 8.35 * s, y: rect.minY + 14.4 * s))
        path.addLine(to: CGPoint(x: rect.minX + 15.65 * s, y: rect.minY + 14.4 * s))
        return path
    }
}

private struct PhoneSpeakerAndHomeShape: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        var path = Path()
        path.move(to: CGPoint(x: rect.minX + 10.25 * s, y: rect.minY + 5.25 * s))
        path.addLine(to: CGPoint(x: rect.minX + 13.75 * s, y: rect.minY + 5.25 * s))
        path.move(to: CGPoint(x: rect.minX + 9.75 * s, y: rect.minY + 18.75 * s))
        path.addLine(to: CGPoint(x: rect.minX + 14.25 * s, y: rect.minY + 18.75 * s))
        return path
    }
}

private struct PhoneReticleRingShape: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        return Path(ellipseIn: CGRect(x: rect.minX + (12 - 3.1) * s, y: rect.minY + (12 - 3.1) * s, width: 6.2 * s, height: 6.2 * s))
    }
}

private struct PhoneReticleDotShape: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 24
        return Path(ellipseIn: CGRect(x: rect.minX + (12 - 1.35) * s, y: rect.minY + (12 - 1.35) * s, width: 2.7 * s, height: 2.7 * s))
    }
}
