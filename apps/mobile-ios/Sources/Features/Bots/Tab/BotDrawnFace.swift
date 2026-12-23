import SwiftUI

/// A drawn face, GOAT's mark or a preset. It moves only when it was asked to, is on screen in the open tab with the app
/// active and Reduce Motion off, and holds the screen's one motion. Otherwise it is the still drawing.
struct BotDrawnFace: View {
    enum Drawing: Equatable {
        case goat(ink: Color)
        case preset(BotFacePreset, colorHex: String)
    }

    @Environment(\.workspaceTabActive) private var tabActive
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let drawing: Drawing
    let size: CGFloat
    let eyeColor: Color
    var seed = ""
    var request: BotFaceMotionRequest?
    var arbiter = BotFaceMotionArbiter.shared
    @State private var id = UUID()
    @State private var isScrolledAway = false

    /// What this face may claim now.
    static func claim(
        _ request: BotFaceMotionRequest?, tabActive: Bool, sceneActive: Bool, reduceMotion: Bool, isScrolledAway: Bool
    ) -> BotFaceMotionRequest? {
        tabActive && sceneActive && !reduceMotion && !isScrolledAway ? request : nil
    }

    var body: some View {
        let claim = Self.claim(
            request, tabActive: tabActive, sceneActive: scenePhase == .active, reduceMotion: reduceMotion, isScrolledAway: isScrolledAway
        )
        if request == nil {
            still
        } else {
            Group {
                #if canImport(UIKit)
                if let claim, arbiter.owner == id {
                    BotFaceMotionLayerView(drawing: drawing, size: size, eyeColor: eyeColor, motion: .motion(for: claim.state, seed: seed))
                        .frame(width: size, height: size)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                } else {
                    still
                }
                #else
                // No motion on a Mac, but the same way with touches.
                still.allowsHitTesting(claim == nil || arbiter.owner != id)
                #endif
            }
            // The moving layer lets touches through, so the face says here where it is. The button around it needs that.
            .contentShape(Rectangle())
            .onScrollVisibilityChange(threshold: 0.2) { isScrolledAway = !$0 }
            .onAppear { arbiter.claim(claim, for: id) }
            .onChange(of: claim) { _, next in arbiter.claim(next, for: id) }
            .onDisappear { arbiter.claim(nil, for: id) }
        }
    }

    @ViewBuilder
    private var still: some View {
        switch drawing {
        case .goat(let ink): GoatBotGlyphView(size: size, inkColor: ink, eyeColor: eyeColor)
        case .preset(let preset, let colorHex): BotPresetFace(preset: preset, colorHex: colorHex, size: size, eyeColor: eyeColor)
        }
    }
}

extension GoatBotFullViewModel {
    /// What the face at the top of the chat says. Nil, a still face, while the computer is away.
    var faceMotion: BotFaceMotionRequest? {
        guard isBotOnline else { return nil }
        let state: BotFaceMotionState = if !approvals.isEmpty || !questions.isEmpty || !personRequests.isEmpty {
            .waiting
        } else if turnRunning {
            liveStatus == .thinking ? .reading : .working
        } else {
            activeWork.isEmpty ? .idle : .working
        }
        return BotFaceMotionRequest(state: state, place: .header)
    }
}

extension BotFaceMotionRequest {
    init?(_ bot: BotRosterItem, status: BotStatusLine) {
        guard bot.activityState != .offline else { return nil }
        self.init(state: status.needsYou ? .waiting : status.working ? .working : .idle, place: .list, since: status.working ? bot.workingStartedAt : nil)
    }
}

extension BotDrawnFace.Drawing {
    var isGoat: Bool { if case .goat = self { true } else { false } }

    /// The same outline and eye boxes as `GoatBotGlyphView` and `BotPresetFace`.
    func outline(size: CGFloat) -> CGPath {
        let box = CGRect(x: 0, y: 0, width: size, height: size)
        return switch self {
        case .goat: GoatGlyphShape().path(in: box).cgPath
        case .preset(let preset, _): BotFaceShape(svg: preset.body).path(in: box).cgPath
        }
    }

    func eyes(size: CGFloat) -> (left: CGRect, right: CGRect) {
        switch self {
        case .goat:
            let width = max(1.5, size * 0.1), height = max(3, size * 0.2), gap = size * 0.14
            let top = size / 2 + size * 0.08 - height / 2
            return (
                CGRect(x: size / 2 - gap / 2 - width, y: top, width: width, height: height),
                CGRect(x: size / 2 + gap / 2, y: top, width: width, height: height)
            )
        case .preset(let preset, _):
            let scale = size / 40
            func eye(_ x: Double, _ y: Double) -> CGRect { CGRect(x: x * scale, y: y * scale, width: 3.2 * scale, height: 6.6 * scale) }
            return (eye(preset.leftEyeX, preset.leftEyeY), eye(preset.rightEyeX, preset.rightEyeY))
        }
    }

    func ink(in environment: EnvironmentValues) -> CGColor {
        switch self {
        case .goat(let ink): return ink.resolve(in: environment).cgColor
        case .preset(_, let colorHex):
            let rgb = BotFacePresets.rgb(hex: colorHex)
            return CGColor(srgbRed: rgb.red, green: rgb.green, blue: rgb.blue, alpha: 1)
        }
    }
}

#if canImport(UIKit)
import UIKit

private struct BotFaceMotionLayerView: UIViewRepresentable {
    let drawing: BotDrawnFace.Drawing
    let size: CGFloat
    let eyeColor: Color
    let motion: BotFaceMotion

    func makeUIView(context: Context) -> BotFaceMotionUIView {
        let view = BotFaceMotionUIView()
        view.isUserInteractionEnabled = false
        return view
    }

    func updateUIView(_ view: BotFaceMotionUIView, context: Context) {
        view.show(
            .init(drawing: drawing, size: size, ink: drawing.ink(in: context.environment), eyes: eyeColor.resolve(in: context.environment).cgColor, motion: motion),
            scale: context.environment.displayScale
        )
    }
}

final class BotFaceMotionUIView: UIView {
    struct Face: Equatable {
        let drawing: BotDrawnFace.Drawing
        let size: CGFloat
        let ink: CGColor
        let eyes: CGColor
        let motion: BotFaceMotion
    }

    private var shown: Face?

    /// Starts over only when the face changed, so a redraw of the screen does not restart the loop.
    func show(_ face: Face, scale: CGFloat) {
        guard face != shown else { return }
        shown = face
        layer.sublayers?.forEach { $0.removeFromSuperlayer() }
        let head = CAShapeLayer()
        head.frame = CGRect(x: 0, y: 0, width: face.size, height: face.size)
        head.path = face.drawing.outline(size: face.size)
        head.fillColor = face.ink
        head.contentsScale = scale
        let boxes = face.drawing.eyes(size: face.size)
        for (box, side) in [(boxes.left, -1.0), (boxes.right, 1.0)] {
            let eye = CAShapeLayer()
            eye.frame = box
            eye.path = CGPath(roundedRect: eye.bounds, cornerWidth: box.width / 2, cornerHeight: box.width / 2, transform: nil)
            eye.fillColor = face.eyes
            eye.contentsScale = scale
            eye.add(face.motion.eyeAnimation(side: side, isSpherical: face.drawing.isGoat, size: face.size), forKey: "motion")
            head.addSublayer(eye)
        }
        head.add(face.motion.bodyAnimation(size: face.size), forKey: "motion")
        layer.addSublayer(head)
    }
}
#endif
