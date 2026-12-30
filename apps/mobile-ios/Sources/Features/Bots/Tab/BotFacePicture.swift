import CoreGraphics
import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Whose head it is: GOAT's or a member shape.
enum BotFaceRig: Hashable, Sendable {
    case goat
    case member(String)

    /// The name the engine knows it by.
    var name: String {
        switch self {
        case .goat: "goat"
        case .member(let shape): shape
        }
    }
}

/// The still picture of a state, in face units: the box from 2, 2 that is 20 wide. Every face of one shape shares it.
final class BotFaceStill {
    /// Head, horns and ears as one outline.
    let outline: CGPath
    let eyes: CGPath
    let eyesOpacity: Double
    /// The parts in front of the eyes, and the highlight on them.
    let front: CGPath
    let near: CGPath
    let nearOpacity: Double
    /// Turns, tilts and squashes the picture around the ground.
    let transform: CGAffineTransform

    init(outline: CGPath, eyes: CGPath, eyesOpacity: Double, front: CGPath, near: CGPath, nearOpacity: Double, transform: CGAffineTransform) {
        self.outline = outline
        self.eyes = eyes
        self.eyesOpacity = eyesOpacity
        self.front = front
        self.near = near
        self.nearOpacity = nearOpacity
        self.transform = transform
    }

    private struct Key: Hashable { let rig: BotFaceRig; let state: BotFaceMotionState; let bowedAt: CGFloat? }
    @MainActor private static var known: [Key: BotFaceStill] = [:]

    /// At most 17 heads in 8 states, so none is ever dropped. With `bowedAt`, the size of the face, it is the failed face
    /// after its shake.
    @MainActor
    static func of(_ rig: BotFaceRig, _ state: BotFaceMotionState, bowedAt: CGFloat? = nil) -> BotFaceStill {
        let key = Key(rig: rig, state: state, bowedAt: bowedAt)
        if let still = known[key] { return still }
        #if canImport(GoatClientCore)
        let still: BotFaceStill
        if let bowedAt {
            let engine = BotFaceEngine(rig: rig.name, seed: "", sizePx: bowedAt, state: .failed)
            engine.finishShake()
            still = BotFaceStill(engine.frame())
        } else {
            still = BotFaceStill(botFaceRest(rig: rig.name, state: state.shared))
        }
        #else
        let still = BotFaceStill(withoutEngine: rig)
        #endif
        known[key] = still
        return still
    }
}

#if canImport(GoatClientCore)
extension BotFaceEngine {
    /// Nothing follows the head shake of a failed face, so the first rest this long is its end.
    static let restAfterShake = 1000.0

    /// Puts the head down as it is after the shake. The engine takes at most 50 ms of movement at a time.
    func finishShake() {
        for _ in 0..<400 where nextWakeMs() <= Self.restAfterShake { advance(dtMs: 50) }
    }
}

extension BotFaceStill {
    convenience init(_ frame: FfiBotFaceFrame) {
        let pen = BotFacePen()
        pen.read(frame)
        self.init(
            outline: pen.path(.back, .body, .front), eyes: pen.path(.eyes), eyesOpacity: pen.opacity(.eyes), front: pen.path(.front),
            near: pen.path(.near), nearOpacity: pen.opacity(.near), transform: frame.transform
        )
    }
}

extension FfiBotFaceFrame {
    var transform: CGAffineTransform { CGAffineTransform(a: a, b: b, c: c, d: d, tx: tx, ty: ty) }
}

/// Reads the packed outlines of a picture and draws paths from them. It keeps its buffers from one picture to the next.
final class BotFacePen {
    private var points: [SIMD2<Float>] = []
    private var ends: [UInt16] = []
    private var layers: [FfiBotFaceLayer] = []

    func read(_ frame: FfiBotFaceFrame) {
        Self.copy(frame.points, into: &points)
        Self.copy(frame.ends, into: &ends)
        layers = frame.layers
    }

    func opacity(_ role: FfiBotFaceLayerRole) -> Double { layers.first { $0.role == role }?.opacity ?? 0 }

    /// The layers as one path. All contours run the same way, so a nonzero fill joins them.
    func path(_ roles: FfiBotFaceLayerRole..., transform: CGAffineTransform = .identity) -> CGPath {
        let path = CGMutablePath()
        for layer in layers where roles.contains(layer.role) {
            let first = Int(layer.firstContour)
            for contour in first..<first + Int(layer.contours) {
                // A picture that names more than it holds is drawn without the rest.
                guard contour < ends.count else { break }
                let start = contour == 0 ? 0 : Int(ends[contour - 1]), end = Int(ends[contour])
                guard end - start > 2, end <= points.count else { continue }
                path.move(to: point(start), transform: transform)
                for index in start + 1..<end { path.addLine(to: point(index), transform: transform) }
                path.closeSubpath()
            }
        }
        return path
    }

    private func point(_ index: Int) -> CGPoint { CGPoint(x: CGFloat(points[index].x), y: CGFloat(points[index].y)) }

    /// The bytes are little-endian, as every Apple device is.
    private static func copy<Element: BitwiseCopyable>(_ bytes: Data, into list: inout [Element]) where Element: ExpressibleByZero {
        let count = bytes.count / MemoryLayout<Element>.stride
        if list.count < count { list.append(contentsOf: repeatElement(.zeroValue, count: count - list.count)) }
        _ = list.withUnsafeMutableBytes { bytes.copyBytes(to: $0, count: count * MemoryLayout<Element>.stride) }
    }
}

private protocol ExpressibleByZero { static var zeroValue: Self { get } }
extension SIMD2<Float>: ExpressibleByZero { static var zeroValue: Self { .zero } }
extension UInt16: ExpressibleByZero { static var zeroValue: Self { 0 } }
#else
extension BotFaceStill {
    /// `swift test` on a Mac links no engine. The outline and eyes the app had before stand in, the same in every state.
    convenience init(withoutEngine rig: BotFaceRig) {
        let box = CGRect(x: 2, y: 2, width: 20, height: 20)
        let eyes = CGMutablePath()
        let outline: CGPath
        switch rig {
        case .goat:
            outline = GoatGlyphShape().path(in: box).cgPath
            for x in [8.6, 13.4] {
                eyes.addRoundedRect(in: CGRect(x: x, y: 11.6, width: 2, height: 4), cornerWidth: 1, cornerHeight: 1)
            }
        case .member(let shape):
            let preset = BotFacePresets.shapes.first { $0.id == shape } ?? BotFacePresets.shapes[1]
            outline = BotFacePath.shape(from: preset.body).applying(CGAffineTransform(a: 0.5, b: 0, c: 0, d: 0.5, tx: 2, ty: 2)).cgPath
            for (x, y) in [(preset.leftEyeX, preset.leftEyeY), (preset.rightEyeX, preset.rightEyeY)] {
                eyes.addRoundedRect(in: CGRect(x: x / 2 + 2, y: y / 2 + 2, width: 1.6, height: 3.3), cornerWidth: 0.8, cornerHeight: 0.8)
            }
        }
        self.init(outline: outline, eyes: eyes, eyesOpacity: 1, front: CGMutablePath(), near: CGMutablePath(), nearOpacity: 0, transform: .identity)
    }
}
#endif
