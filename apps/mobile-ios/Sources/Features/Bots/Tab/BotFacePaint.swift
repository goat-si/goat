import CoreGraphics
import SwiftUI

/// The colours of a face (docs/design/2026-12-23-bot-face-3d-prd.md 4.2), the same on every client.
struct BotFacePaint: Equatable {
    /// A soft light in face units: it follows the head, not the outline.
    struct Glow: Equatable {
        struct Stop: Equatable { let color: CGColor; let at: CGFloat }
        let centre: CGPoint
        let radii: CGSize
        let stops: [Stop]
    }

    struct Ground: Equatable {
        let centre: CGPoint
        let radii: CGSize
        let color: CGColor
    }

    /// The flat colour under everything. Small faces show only this.
    let base: CGColor
    let dome: Glow?
    /// The light from below, over everything but the eyes.
    let sheen: Glow?
    let eyes: CGColor
    let near: CGColor
    /// The shadow on the ground, under large faces only. It does not turn with the head.
    let ground: Ground?

    /// Up to this size a face is one flat colour.
    static let flatSize: CGFloat = 20
    /// From here on a face stands on the ground and answers touch.
    static let heroSize: CGFloat = 56

    @MainActor
    static func paint(_ drawing: BotDrawnFace.Drawing, size: CGFloat, isDark: Bool) -> BotFacePaint {
        let isFlat = size <= flatSize, isHero = size >= heroSize
        // Where the light falls inside the outline of the face at rest: 38 % 30 % 68 % and 62 % 86 % 54 % of its box.
        let box = BotFaceStill.of(drawing.rig, .idle).outline.boundingBoxOfPath
        func glow(_ x: CGFloat, _ y: CGFloat, _ radius: CGFloat, _ stops: [Glow.Stop]) -> Glow? {
            isFlat ? nil : Glow(
                centre: CGPoint(x: box.minX + box.width * x, y: box.minY + box.height * y),
                radii: CGSize(width: box.width * radius, height: box.height * radius), stops: stops
            )
        }
        func dome(_ stops: [Glow.Stop]) -> Glow? { glow(0.38, 0.30, 0.68, stops) }
        func sheen(_ strength: CGFloat) -> Glow? { glow(0.62, 0.86, 0.54, [.init(color: white(strength), at: 0), .init(color: white(0), at: 1)]) }
        func highlight(_ strength: CGFloat) -> Glow? {
            dome([.init(color: white(strength), at: 0), .init(color: white(0), at: 0.48), .init(color: black(0.22), at: 1)])
        }
        let shade = black(isDark ? 0.48 : 0.14)

        switch drawing {
        case .goat(let colorHex):
            let ground = isHero ? Ground(centre: CGPoint(x: 12, y: 21.2), radii: CGSize(width: 6.2, height: 1.3), color: shade) : nil
            let light = sheen(isDark ? 0.45 : 0.06)
            guard let colorHex else {
                let velvet: [UInt32] = isDark ? [0xFFFFFF, 0xF1F2F5, 0xD3D7E0] : [0x2B2D32, 0x121316, 0x08090B]
                return BotFacePaint(
                    base: hex(isDark ? 0xF2F3F6 : 0x0B0C0E),
                    dome: dome([.init(color: hex(velvet[0]), at: 0), .init(color: hex(velvet[1]), at: 0.48), .init(color: hex(velvet[2]), at: 1)]),
                    sheen: light, eyes: hex(isDark ? 0x0E1014 : 0xFFFFFF), near: hex(isDark ? 0xC3C9D4 : 0x30333A), ground: ground
                )
            }
            return BotFacePaint(base: color(colorHex), dome: highlight(0.18), sheen: light, eyes: white(1), near: white(0.12), ground: ground)
        case .preset(_, let colorHex):
            return BotFacePaint(
                base: color(colorHex), dome: highlight(0.2), sheen: sheen(0.1), eyes: white(1), near: white(0),
                ground: isHero ? Ground(centre: CGPoint(x: 12, y: 21), radii: CGSize(width: 6, height: 1.25), color: shade) : nil
            )
        }
    }

    /// The colour the person gave GOAT, or nil for its own: `isNeutralMainFaceColor` in packages/bot-face/src/shapes.ts.
    static func goatColor(_ stored: String?) -> String? {
        let color = stored?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        guard !["", "zinc", "#0169cc", "#18181b"].contains(color) else { return nil }
        return BotFaceResolvedPresentation.resolveExplicitColorHex(color)
    }

    private static func white(_ alpha: CGFloat) -> CGColor { CGColor(srgbRed: 1, green: 1, blue: 1, alpha: alpha) }
    private static func black(_ alpha: CGFloat) -> CGColor { CGColor(srgbRed: 0, green: 0, blue: 0, alpha: alpha) }
    private static func hex(_ value: UInt32) -> CGColor {
        CGColor(
            srgbRed: CGFloat(value >> 16 & 0xFF) / 255, green: CGFloat(value >> 8 & 0xFF) / 255, blue: CGFloat(value & 0xFF) / 255, alpha: 1
        )
    }
    private static func color(_ hex: String) -> CGColor {
        let rgb = BotFacePresets.rgb(hex: hex)
        return CGColor(srgbRed: rgb.red, green: rgb.green, blue: rgb.blue, alpha: 1)
    }
}

extension BotFacePaint.Ground {
    /// A face in the air throws a smaller and fainter shadow. `lift` is its height in face units.
    static func fade(lift: Double) -> Double { 1 / (1 + max(0, lift) * 0.18) }
}
