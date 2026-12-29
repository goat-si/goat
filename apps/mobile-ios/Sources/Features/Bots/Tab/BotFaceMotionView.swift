#if canImport(UIKit) && canImport(GoatClientCore)
import GoatClientCore
import SwiftUI
import UIKit
import UIKit.UIGestureRecognizerSubclass

/// The one face that moves. SwiftUI makes it when a face gets the screen's motion and changes it when the state or the
/// colours do. Between those only its layers change.
struct BotFaceMotionView: UIViewRepresentable {
    let id: UUID
    let face: BotFaceMotionUIView.Face
    let cues: BotFaceCues
    /// A failed face that shook its head before starts with its head down.
    let hasShaken: Bool
    let onShaken: () -> Void

    func makeUIView(context: Context) -> BotFaceMotionUIView {
        let view = BotFaceMotionUIView(face, id: id, hasShaken: hasShaken)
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
        /// Not drawn. A new message wakes a face that rests, also when its state stays the same.
        var facts: BotFaceFacts?
    }

    /// An idle face that nobody touched and that has no news rests after this long, until the next touch or news.
    static let idleLimit = 60_000.0

    private var face: Face
    private var engine: BotFaceEngine
    private let id: UUID
    private let pen = BotFacePen()
    private let picture: BotFaceLayers
    private lazy var clock = BotFaceClock { [weak self] in self?.step($0) ?? 0 }
    /// Pictures drawn since the view was made, for tests and measurements.
    private(set) var pictures = 0
    var onShaken: (() -> Void)?
    private var hasShaken: Bool
    private var hasStopped = false
    /// Milliseconds since the last touch or news.
    private var quiet = 0.0
    private lazy var hand = BotFaceHandWatch { [weak self] in self?.wakeUp() }
    /// Told when the view is on the screen.
    weak var cues: BotFaceCues?

    var state: BotFaceMotionState { face.state }
    var ticks: Int { clock.ticks }
    var isTicking: Bool { clock.isTicking }
    var isWaiting: Bool { clock.isWaiting }
    /// It rests and no timer will wake it.
    var isAtRest: Bool { clock.isRunning && !clock.isTicking && !clock.isWaiting }

    init(_ face: Face, id: UUID = UUID(), hasShaken: Bool = false) {
        self.face = face
        self.id = id
        self.hasShaken = hasShaken
        engine = Self.engine(of: id, for: face, hasShaken: hasShaken)
        picture = BotFaceLayers(paint: face.paint, size: face.size)
        super.init(frame: CGRect(x: 0, y: 0, width: face.size, height: face.size))
        isUserInteractionEnabled = false
        isAccessibilityElement = false
        layer.addSublayer(picture.root)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    /// Starts from the still picture, which the screen shows until now.
    private static func engine(of id: UUID, for face: Face, hasShaken: Bool) -> BotFaceEngine {
        let engine = BotFaceLastEngine.take(of: id, for: face)
            ?? BotFaceEngine(rig: face.rig.name, seed: face.seed, sizePx: face.size, state: face.state.shared)
        if hasShaken, face.state == .failed { engine.finishShake() }
        return engine
    }

    func show(_ next: Face) {
        guard next != face else { return }
        let before = face
        clock.wake {
            // Not before: the rest that ends here still belongs to the old state.
            quiet = 0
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

    /// The person is there.
    func wakeUp() {
        guard isAtRest else { return quiet = 0 }
        clock.wake { quiet = 0 }
    }

    func perform(_ cue: BotFaceCue) {
        clock.wake {
            quiet = 0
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
        hand.view?.removeGestureRecognizer(hand)
        guard clock.isRunning else { return }
        clock.stop()
        hasStopped = true
        BotFaceLastEngine.keep(engine, of: id, showing: face)
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard let window else { return stop() }
        window.addGestureRecognizer(hand)
        quiet = 0
        picture.contentsScale = traitCollection.displayScale
        if hasStopped { engine = Self.engine(of: id, for: face, hasShaken: hasShaken) }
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
        quiet += milliseconds
        return step.nextWakeMs > 0 && mayRest ? .infinity : step.nextWakeMs
    }

    /// Between two moves an idle face mostly comes back to its still picture. It stops there, so no move is cut short.
    private var mayRest: Bool {
        guard face.state == .idle, quiet >= Self.idleLimit else { return false }
        return engine.frame() == botFaceRest(rig: face.rig.name, state: face.state.shared)
    }

    #if DEBUG
    /// Moves the face without the display.
    @discardableResult
    func advanceForTests(_ milliseconds: Double) -> Double { step(milliseconds) }
    var showsStillPictureForTests: Bool { engine.frame() == botFaceRest(rig: face.rig.name, state: face.state.shared) }
    /// Where the head, horns and ears are.
    var outlineForTests: CGRect { picture.outline }
    #endif

    func draw(_ frame: FfiBotFaceFrame) {
        pictures += 1
        pen.read(frame)
        picture.draw(pen, frame)
    }
}

/// Notices that a finger comes down anywhere in the window and leaves the touch to everyone else.
private final class BotFaceHandWatch: UIGestureRecognizer {
    private let onTouch: () -> Void

    init(onTouch: @escaping () -> Void) {
        self.onTouch = onTouch
        super.init(target: nil, action: nil)
        cancelsTouchesInView = false
        delaysTouchesBegan = false
        delaysTouchesEnded = false
    }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        onTouch()
        state = .failed
    }

    override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }
    override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }
}

/// The engine of the face that stopped last. When that face moves again it goes on with it, because it knows when it last
/// turned in full and how long it has been calm. Only one is kept.
@MainActor
private enum BotFaceLastEngine {
    private static var kept: (id: UUID, engine: BotFaceEngine, face: BotFaceMotionUIView.Face, since: CFTimeInterval)?

    static func keep(_ engine: BotFaceEngine, of id: UUID, showing face: BotFaceMotionUIView.Face) {
        // A finger that is still down lifts where nobody tells the engine.
        engine.dragEnd()
        kept = (id, engine, face, CACurrentMediaTime())
    }

    static func take(of id: UUID, for face: BotFaceMotionUIView.Face) -> BotFaceEngine? {
        guard let last = kept, last.id == id, last.face.rig == face.rig, last.face.seed == face.seed else { return nil }
        kept = nil
        // At size 0 a face is always still. That ends the move it was in, and the time away passes at rest.
        last.engine.setSize(sizePx: 0)
        last.engine.advance(dtMs: (CACurrentMediaTime() - last.since) * 1000)
        last.engine.setState(state: face.state.shared)
        last.engine.setSize(sizePx: face.size)
        return last.engine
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

    fileprivate var outline: CGRect { head.outline.path?.boundingBox ?? .zero }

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
