#if canImport(UIKit) && canImport(GoatClientCore)
import GoatClientCore
import SwiftUI
import UIKit

/// The one face that moves. SwiftUI makes it when a face gets the screen's motion and changes it when the state or the
/// colours do. Between those only its layers change.
struct BotFaceMotionView: UIViewRepresentable {
    let face: BotFaceMotionUIView.Face
    let cues: BotFaceCues
    /// A failed face that shook its head before starts with its head down.
    let hasShaken: Bool
    let onShaken: () -> Void

    func makeUIView(context: Context) -> BotFaceMotionUIView {
        let view = BotFaceMotionUIView(face, hasShaken: hasShaken)
        view.onShaken = onShaken
        cues.attach(view)
        return view
    }

    func updateUIView(_ view: BotFaceMotionUIView, context: Context) { view.show(face) }

    static func dismantleUIView(_ view: BotFaceMotionUIView, coordinator: Void) { view.stop() }
}

final class BotFaceMotionUIView: UIView {
    struct Face: Equatable {
        let rig: BotFaceRig
        let seed: String
        let size: CGFloat
        let state: BotFaceMotionState
        let paint: BotFacePaint
    }

    private var face: Face
    private var engine: BotFaceEngine
    private let pen = BotFacePen()
    private let picture: BotFaceLayers
    private lazy var clock = BotFaceClock { [weak self] in self?.step($0) ?? 0 }
    /// Pictures drawn since the view was made, for tests and measurements.
    private(set) var pictures = 0
    var onShaken: (() -> Void)?
    private var hasShaken: Bool
    private var hasStopped = false
    /// Told when the view is on the screen.
    weak var cues: BotFaceCues?

    var state: BotFaceMotionState { face.state }
    var ticks: Int { clock.ticks }
    var isTicking: Bool { clock.isTicking }
    var isWaiting: Bool { clock.isWaiting }

    init(_ face: Face, hasShaken: Bool = false) {
        self.face = face
        self.hasShaken = hasShaken
        engine = Self.engine(for: face, hasShaken: hasShaken)
        picture = BotFaceLayers(paint: face.paint, size: face.size)
        super.init(frame: CGRect(x: 0, y: 0, width: face.size, height: face.size))
        isUserInteractionEnabled = false
        isAccessibilityElement = false
        layer.addSublayer(picture.root)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    private static func engine(for face: Face, hasShaken: Bool) -> BotFaceEngine {
        let engine = BotFaceEngine(rig: face.rig.name, seed: face.seed, sizePx: face.size, state: face.state.shared)
        if hasShaken, face.state == .failed { engine.finishShake() }
        return engine
    }

    func show(_ next: Face) {
        guard next != face else { return }
        let before = face
        clock.wake {
            // Not before: the rest that ends here still belongs to the old state.
            face = next
            hasShaken = false
            if next.state != before.state { engine.setState(state: next.state.shared) }
            if next.size != before.size { engine.setSize(sizePx: next.size) }
        }
        if next.paint != before.paint || next.size != before.size {
            picture.dress(next.paint, size: next.size)
            draw(engine.frame())
        }
    }

    func perform(_ cue: BotFaceCue) {
        clock.wake {
            switch cue {
            case .tap: engine.tap()
            case .dragStart: engine.dragStart()
            case .drag(let by, let milliseconds): engine.dragBy(dxPx: by.width, dyPx: by.height, dtMs: milliseconds)
            case .dragEnd: engine.dragEnd()
            case .look(let x, let y, let milliseconds): engine.lookAt(x: x, y: y, holdMs: milliseconds)
            case .nod: engine.play(move: .nod)
            }
        }
    }

    func stop() {
        guard clock.isRunning else { return }
        clock.stop()
        hasStopped = true
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil else { return stop() }
        picture.contentsScale = traitCollection.displayScale
        // The screen showed a still picture until now. A new engine starts from it. The old one may be in the middle of a
        // spin, or wait for a finger that is long gone.
        if hasStopped { engine = Self.engine(for: face, hasShaken: hasShaken) }
        draw(engine.frame())
        clock.start(framesPerSecond: Int(botFaceSizeRule(sizePx: face.size).fps))
        cues?.start()
    }

    private func step(_ milliseconds: Double) -> Double {
        let step = engine.step(dtMs: milliseconds)
        if let frame = step.frame { draw(frame) }
        if face.state == .failed, !hasShaken, step.nextWakeMs > BotFaceEngine.restAfterShake {
            hasShaken = true
            onShaken?()
        }
        return step.nextWakeMs
    }

    func draw(_ frame: FfiBotFaceFrame) {
        pictures += 1
        pen.read(frame)
        picture.draw(pen, frame)
    }
}

extension BotFaceEngine {
    /// Nothing follows the head shake of a failed face, so the first rest this long is its end.
    static let restAfterShake = 1000.0

    /// Puts the head down as it is after the shake. The engine takes at most 50 ms of movement at a time.
    func finishShake() {
        for _ in 0..<400 where nextWakeMs() <= Self.restAfterShake { advance(dtMs: 50) }
    }
}

/// The layers of a moving face. They are made once. A picture changes their paths and transforms, never the tree.
@MainActor
private final class BotFaceLayers {
    /// A part of the head: its colour, its light and what lies between them, cut to one outline.
    private final class Part {
        let root = CALayer(), outline = CAShapeLayer(), base = CALayer(), dome = CAGradientLayer(), near = CAShapeLayer(), sheen = CAGradientLayer()

        init() {
            for layer in [base, dome, near, sheen] { root.addSublayer(layer) }
            root.mask = outline
        }
    }

    let root = CALayer()
    private let ground = CAGradientLayer(), head = Part(), eyes = CAShapeLayer(), front = Part()
    private var paint: BotFacePaint
    private var toView = CGAffineTransform.identity

    /// The gradients are drawn on this piece of the face plane, larger than any picture.
    private static let plane = CGRect(x: -14, y: -18, width: 52, height: 52)

    init(paint: BotFacePaint, size: CGFloat) {
        self.paint = paint
        for layer in [ground, head.root, eyes, front.root] { root.addSublayer(layer) }
        for glow in [ground, head.dome, head.sheen, front.dome, front.sheen] { glow.type = .radial }
        dress(paint, size: size)
    }

    var contentsScale: CGFloat = 1 {
        didSet { for layer in [head.outline, head.near, eyes, front.outline, front.near] { layer.contentsScale = contentsScale } }
    }

    func dress(_ paint: BotFacePaint, size: CGFloat) {
        self.paint = paint
        toView = CGAffineTransform(scaleX: size / 20, y: size / 20).translatedBy(x: -2, y: -2)
        still {
            for part in [head, front] {
                part.base.frame = Self.plane.applying(toView)
                part.base.backgroundColor = paint.base
                Self.light(part.dome, paint.dome)
                Self.light(part.sheen, paint.sheen)
                part.near.fillColor = paint.near
            }
            eyes.fillColor = paint.eyes
            ground.isHidden = paint.ground == nil
            if let shadow = paint.ground {
                ground.bounds = CGRect(x: 0, y: 0, width: shadow.radii.width * 2 * size / 20, height: shadow.radii.height * 2 * size / 20)
                ground.position = shadow.centre.applying(toView)
                ground.colors = [shadow.color, shadow.color.copy(alpha: 0) ?? shadow.color]
                ground.startPoint = CGPoint(x: 0.5, y: 0.5)
                ground.endPoint = CGPoint(x: 1, y: 1)
            }
        }
    }

    func draw(_ pen: BotFacePen, _ frame: FfiBotFaceFrame) {
        let place = frame.transform.concatenating(toView)
        let light = CGAffineTransform(translationX: Self.plane.minX, y: Self.plane.minY).concatenating(place)
        still {
            head.outline.path = pen.path(.back, .body, .front, transform: place)
            eyes.path = pen.path(.eyes, transform: place)
            eyes.opacity = Float(pen.opacity(.eyes))
            front.outline.path = pen.path(.front, .near, transform: place)
            front.near.path = pen.path(.near, transform: place)
            front.near.opacity = Float(pen.opacity(.near))
            for glow in [head.dome, head.sheen, front.dome, front.sheen] { glow.setAffineTransform(light) }
            if paint.ground != nil {
                let fade = BotFacePaint.Ground.fade(lift: frame.lift)
                ground.setAffineTransform(CGAffineTransform(scaleX: fade, y: fade))
                ground.opacity = Float(fade)
            }
        }
    }

    private static func light(_ layer: CAGradientLayer, _ glow: BotFacePaint.Glow?) {
        layer.isHidden = glow == nil
        guard let glow else { return }
        layer.anchorPoint = .zero
        layer.position = .zero
        layer.bounds = CGRect(origin: .zero, size: plane.size)
        layer.colors = glow.stops.map(\.color)
        layer.locations = glow.stops.map { NSNumber(value: $0.at) }
        let start = CGPoint(x: (glow.centre.x - plane.minX) / plane.width, y: (glow.centre.y - plane.minY) / plane.height)
        layer.startPoint = start
        layer.endPoint = CGPoint(x: start.x + glow.radii.width / plane.width, y: start.y + glow.radii.height / plane.height)
    }

    /// Without the animation Core Animation adds to every change by itself.
    private func still(_ change: () -> Void) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        change()
        CATransaction.commit()
    }
}
#endif
