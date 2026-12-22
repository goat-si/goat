import Foundation
import Observation
import QuartzCore

/// What a bot's face says while it moves (RN `GoatBotFaceState`). The other states of docs/MOTION.md 2.2 hold still here.
enum BotFaceMotionState: Equatable, Sendable {
    /// The person's message is the newest and the bot reads it.
    case reading
    case working
    /// An open question or approval.
    case waiting
    case idle

    /// `faceMotionStatePriority`: work beats attention, and attention beats a face at rest.
    var priority: Int {
        switch self {
        case .reading, .working: 3
        case .waiting: 2
        case .idle: 1
        }
    }
}

/// A face that may move: what it says, where it sits and since when it works.
struct BotFaceMotionRequest: Equatable, Sendable {
    /// `FACE_MOTION_RANK`.
    enum Place: Int, Sendable { case list = 1, header = 2 }

    var state: BotFaceMotionState
    var place: Place
    var since: Date?

    var rank: Int { state.priority * 10 + place.rawValue }
}

/// The eye and body frames of packages/goat2-client/src/shared/botFaceMotion.ts. Lengths are in face units, 20 across.
struct BotFaceMotion: Equatable, Sendable {
    struct Eyes: Equatable, Sendable {
        let at: Double, x: Double, y: Double, scaleY: Double
        init(_ at: Double, _ x: Double, _ y: Double, _ scaleY: Double) {
            (self.at, self.x, self.y, self.scaleY) = (at, x, y, scaleY)
        }
    }
    struct Body: Equatable, Sendable {
        let at: Double, x: Double, y: Double, degrees: Double, scaleX: Double, scaleY: Double
        init(_ at: Double, _ x: Double, _ y: Double, _ degrees: Double, _ scaleX: Double, _ scaleY: Double) {
            (self.at, self.x, self.y, self.degrees, self.scaleX, self.scaleY) = (at, x, y, degrees, scaleX, scaleY)
        }
    }

    static let faceUnits = 20.0

    let cycle: Double
    let eyes: [Eyes]
    let body: [Body]

    /// The seed picks a variant, so two bots at rest do not blink alike.
    static func motion(for state: BotFaceMotionState, seed: String) -> BotFaceMotion {
        switch state {
        case .reading: reading
        case .waiting: waiting
        case .working: working[Int(hash(seed) % UInt32(working.count))]
        case .idle: idle[Int(hash(seed) % UInt32(idle.count))]
        }
    }

    /// `hashSeed`: FNV-1a over UTF-16 units.
    static func hash(_ seed: String) -> UInt32 {
        seed.utf16.reduce(2_166_136_261) { ($0 ^ UInt32($1)) &* 16_777_619 }
    }

    /// `projectSphericalEyeFrame`: a glance turns the eyes on a sphere, so the near eye widens and the far one narrows.
    /// `side` is -1 for the left eye and 1 for the right one; the shift is in face units.
    static func project(x: Double, side: Double) -> (shift: Double, scaleX: Double) {
        guard x != 0 else { return (0, 1) }
        let base = 26 * Double.pi / 180
        let yaw = max(-26, min(26, x / 0.85 * 24)) * Double.pi / 180
        let radius = 3.1 / sin(base)
        return (radius * (sin(side * base + yaw) - sin(side * base)), cos(side * base + yaw) / cos(base))
    }

    static let idle = [
        BotFaceMotion(cycle: 6.8, eyes: [
            .init(0, 0, 0, 1), .init(0.08, 0, 0, 1), .init(0.1, 0, 0, 0.12), .init(0.125, 0, 0, 1), .init(0.36, 0, 0, 1),
            .init(0.4, 0.65, -0.15, 1), .init(0.48, 0.65, -0.15, 1), .init(0.52, 0, 0, 1), .init(0.74, 0, 0, 1),
            .init(0.76, 0, 0, 0.12), .init(0.785, 0, 0, 1), .init(0.805, 0, 0, 0.14), .init(0.83, 0, 0, 1), .init(1, 0, 0, 1),
        ], body: [
            .init(0, 0, 0, 0, 1, 1), .init(0.35, 0, -0.28, 0, 1.008, 1.012), .init(0.44, 0.12, -0.32, 1.8, 1.01, 1.014),
            .init(0.54, 0, -0.08, 0, 1, 1), .init(1, 0, 0, 0, 1, 1),
        ]),
        BotFaceMotion(cycle: 7.2, eyes: [
            .init(0, 0, 0, 1), .init(0.14, 0, 0, 1), .init(0.16, 0, 0, 0.12), .init(0.185, 0, 0, 1), .init(0.46, 0, 0, 1),
            .init(0.5, -0.7, -0.1, 1), .init(0.58, -0.7, -0.1, 1), .init(0.62, 0, 0, 1), .init(0.84, 0, 0, 1),
            .init(0.86, 0, 0, 0.12), .init(0.885, 0, 0, 1), .init(1, 0, 0, 1),
        ], body: [
            .init(0, 0, 0, 0, 1, 1), .init(0.46, 0, -0.22, 0, 1.008, 1.012), .init(0.54, -0.12, -0.32, -2, 1.01, 1.014),
            .init(0.64, 0, 0, 0, 1, 1), .init(1, 0, 0, 0, 1, 1),
        ]),
        BotFaceMotion(cycle: 6.4, eyes: [
            .init(0, 0, 0, 1), .init(0.18, 0, 0, 1), .init(0.2, 0, 0, 0.12), .init(0.22, 0, 0, 1), .init(0.245, 0, 0, 0.14),
            .init(0.27, 0, 0, 1), .init(0.58, 0, 0, 1), .init(0.62, 0.5, -0.32, 1), .init(0.69, 0.5, -0.32, 1),
            .init(0.73, 0, 0, 1), .init(1, 0, 0, 1),
        ], body: [
            .init(0, 0, 0, 0, 1, 1), .init(0.58, 0, -0.26, 0, 1.01, 1.012), .init(0.66, 0.08, -0.36, 1.5, 1.012, 1.015),
            .init(0.76, 0, 0, 0, 1, 1), .init(1, 0, 0, 0, 1, 1),
        ]),
    ]

    static let working = [
        BotFaceMotion(cycle: 3.2, eyes: [
            .init(0, 0, 0, 1), .init(0.04, 0, 0, 0.14), .init(0.08, 0, 0, 1), .init(0.34, 0, 0, 1), .init(0.4, 0.85, -0.15, 1),
            .init(0.52, 0.85, -0.15, 1), .init(0.58, -0.65, -0.1, 1), .init(0.68, -0.65, -0.1, 1), .init(0.74, 0, 0, 1),
            .init(1, 0, 0, 1),
        ], body: [
            .init(0, 0, 0, 0, 1, 1), .init(0.2, 0, -0.36, -1.2, 0.992, 1.015), .init(0.42, 0.14, -0.32, 1.8, 0.994, 1.015),
            .init(0.6, -0.12, -0.24, -1.6, 1, 1.008), .init(0.76, 0, 0, 0, 1, 1), .init(1, 0, 0, 0, 1, 1),
        ]),
        BotFaceMotion(cycle: 3.6, eyes: [
            .init(0, 0, 0, 1), .init(0.05, 0, 0, 0.14), .init(0.09, 0, 0, 1), .init(0.12, 0, 0, 0.16), .init(0.16, 0, 0, 1),
            .init(0.44, 0, 0, 1), .init(0.5, -0.85, -0.15, 1), .init(0.62, -0.85, -0.15, 1), .init(0.68, 0, 0, 1), .init(1, 0, 0, 1),
        ], body: [
            .init(0, 0, 0, 0, 1, 1), .init(0.22, 0, -0.38, 1.2, 0.992, 1.015), .init(0.52, -0.14, -0.34, -1.8, 0.994, 1.015),
            .init(0.7, 0, 0, 0, 1, 1), .init(1, 0, 0, 0, 1, 1),
        ]),
    ]

    static let reading = BotFaceMotion(cycle: 2.8, eyes: [
        .init(0, 0, 0, 1), .init(0.1, -0.85, -0.35, 1), .init(0.26, 0.85, -0.32, 1), .init(0.34, 0.85, -0.32, 1),
        .init(0.4, 0, 0, 1), .init(0.44, 0, 0, 0.16), .init(0.48, 0, 0, 1), .init(1, 0, 0, 1),
    ], body: [
        .init(0, 0, 0, 0, 1, 1), .init(0.12, -0.12, -0.26, -2.4, 1, 1.01), .init(0.3, 0.14, -0.3, 2.2, 1, 1.01),
        .init(0.44, 0, 0, 0, 1, 1), .init(1, 0, 0, 0, 1, 1),
    ])

    static let waiting = BotFaceMotion(cycle: 3.4, eyes: [
        .init(0, 0, 0, 1), .init(0.1, 0.35, -0.35, 1.04), .init(0.28, 0.35, -0.35, 1.04), .init(0.34, 0, 0, 1),
        .init(0.38, 0, 0, 0.14), .init(0.42, 0, 0, 1), .init(1, 0, 0, 1),
    ], body: [
        .init(0, 0, 0, 0, 1, 1), .init(0.12, 0, -0.5, -2.8, 1.012, 1.015), .init(0.28, 0, -0.4, -2.4, 1.01, 1.01),
        .init(0.4, 0, 0, 0, 1, 1), .init(1, 0, 0, 0, 1, 1),
    ])
}

/// One moving face per screen (`createFaceMotionArbiter`): the highest rank, then the work that started last, then the
/// face that asked last.
@MainActor
@Observable
final class BotFaceMotionArbiter {
    static let shared = BotFaceMotionArbiter()

    private struct Claim { let rank: Int; let since: Date; let order: Int }

    private(set) var owner: UUID?
    @ObservationIgnored private var claims: [UUID: Claim] = [:]
    @ObservationIgnored private var order = 0

    /// Nil gives the claim up.
    func claim(_ request: BotFaceMotionRequest?, for face: UUID) {
        if let request {
            order += 1
            claims[face] = Claim(rank: request.rank, since: request.since ?? .distantPast, order: order)
        } else if claims.removeValue(forKey: face) == nil {
            return
        }
        let next = claims.max { ($0.value.rank, $0.value.since, $0.value.order) < ($1.value.rank, $1.value.since, $1.value.order) }?.key
        if owner != next { owner = next }
    }
}

extension BotFaceMotion {
    /// Core Animation plays the loop in the system's render process, so a moving face costs the app nothing per frame.
    func bodyAnimation(size: Double) -> CAKeyframeAnimation {
        let unit = size / Self.faceUnits
        return loop(at: body.map(\.at), transforms: body.map { frame in
            var move = CATransform3DMakeTranslation(frame.x * unit, frame.y * unit, 0)
            move = CATransform3DRotate(move, frame.degrees * .pi / 180, 0, 0, 1)
            return CATransform3DScale(move, frame.scaleX, frame.scaleY, 1)
        })
    }

    /// Only GOAT's own eyes turn on a sphere; a preset's eyes slide (MobileBotFacePreset.tsx).
    func eyeAnimation(side: Double, isSpherical: Bool, size: Double) -> CAKeyframeAnimation {
        let unit = size / Self.faceUnits
        return loop(at: eyes.map(\.at), transforms: eyes.map { frame in
            let turn = isSpherical ? Self.project(x: frame.x, side: side) : (shift: frame.x, scaleX: 1)
            return CATransform3DScale(CATransform3DMakeTranslation(turn.shift * unit, frame.y * unit, 0), turn.scaleX, frame.scaleY, 1)
        })
    }

    private func loop(at times: [Double], transforms: [CATransform3D]) -> CAKeyframeAnimation {
        let animation = CAKeyframeAnimation(keyPath: "transform")
        animation.keyTimes = times.map { NSNumber(value: $0) }
        animation.values = transforms.map { NSValue(caTransform3D: $0) }
        animation.duration = cycle
        animation.calculationMode = .linear
        animation.repeatCount = .infinity
        animation.isRemovedOnCompletion = false
        animation.preferredFrameRateRange = CAFrameRateRange(minimum: 15, maximum: 60, preferred: 30)
        return animation
    }
}
