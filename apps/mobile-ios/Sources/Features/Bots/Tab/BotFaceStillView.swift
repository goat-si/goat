import SwiftUI

/// A face at rest. It draws once and again only when its state, size or colours change.
struct BotFaceStillView: View {
    @Environment(\.goatPalette) private var palette
    let drawing: BotDrawnFace.Drawing
    let state: BotFaceMotionState
    let size: CGFloat
    /// A failed face keeps its head down after the shake.
    var isBowed = false

    var body: some View {
        let still = BotFaceStill.of(drawing.rig, state, bowedAt: isBowed ? size : nil)
        let paint = BotFacePaint.paint(drawing, size: size, isDark: RNWorkspaceSurfaces.isDark(palette))
        // A tilted head and its shadow reach over the box, and a canvas cuts at its edge.
        let margin = (size * 0.1).rounded(.up)
        Color.clear
            .frame(width: size, height: size)
            .overlay {
                Canvas { context, _ in
                    context.translateBy(x: margin, y: margin)
                    context.scaleBy(x: size / 20, y: size / 20)
                    context.translateBy(x: -2, y: -2)
                    paint.draw(still, in: context)
                }
                .frame(width: size + 2 * margin, height: size + 2 * margin)
                .allowsHitTesting(false)
            }
            // Nothing drawn here takes a touch, so a button around the face would have nothing to hit.
            .contentShape(Rectangle())
            .accessibilityHidden(true)
    }
}

extension BotFacePaint {
    /// Draws in face units. Every light fills the outline itself: a canvas does not keep a clip in place while the
    /// gradient is stretched.
    fileprivate func draw(_ still: BotFaceStill, in canvas: GraphicsContext) {
        if let ground {
            let shadow = Glow(centre: ground.centre, radii: ground.radii, stops: [
                .init(color: ground.color, at: 0), .init(color: ground.color.copy(alpha: 0) ?? ground.color, at: 1),
            ])
            let spot = CGRect(
                x: ground.centre.x - ground.radii.width, y: ground.centre.y - ground.radii.height,
                width: ground.radii.width * 2, height: ground.radii.height * 2
            )
            fill(Path(ellipseIn: spot), with: shadow, in: canvas)
        }
        var head = canvas
        head.concatenate(still.transform)
        let outline = Path(still.outline), front = Path(still.front), near = Path(still.near)
        head.fill(outline, with: .color(Color(cgColor: base)))
        fill(outline, with: dome, in: head)
        fill(outline, with: sheen, in: head)

        var eyesOnly = head
        eyesOnly.opacity = still.eyesOpacity
        eyesOnly.fill(Path(still.eyes), with: .color(Color(cgColor: eyes)))

        guard !front.isEmpty else { return }
        head.fill(front, with: .color(Color(cgColor: base)))
        fill(front, with: dome, in: head)
        var highlight = head
        highlight.opacity = still.nearOpacity
        highlight.fill(near, with: .color(Color(cgColor: self.near)))
        fill(front, with: sheen, in: head)
    }

    private func fill(_ outline: Path, with glow: Glow?, in canvas: GraphicsContext) {
        guard let glow else { return }
        // The light is an ellipse and a canvas only has round ones, so the canvas is stretched and the outline is not.
        let stretch = CGAffineTransform(translationX: glow.centre.x, y: glow.centre.y).scaledBy(x: glow.radii.width, y: glow.radii.height)
        var stretched = canvas
        stretched.concatenate(stretch)
        let gradient = Gradient(stops: glow.stops.map { .init(color: Color(cgColor: $0.color), location: $0.at) })
        stretched.fill(
            outline.applying(stretch.inverted()), with: .radialGradient(gradient, center: .zero, startRadius: 0, endRadius: 1)
        )
    }
}
