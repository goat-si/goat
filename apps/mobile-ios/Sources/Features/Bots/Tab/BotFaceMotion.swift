import Foundation
import Observation

/// What a bot's face says (docs/design/2026-12-23-bot-face-3d-prd.md 3.4).
enum BotFaceMotionState: CaseIterable, Equatable, Sendable {
    /// The person's message is the newest and the bot reads it.
    case reading
    case working
    /// An open question or approval.
    case waiting
    case idle
    /// The computer is being reached.
    case connecting
    case failed
    /// The bot just got done.
    case finished
    /// Nothing happened for two hours.
    case sleeping

    /// `faceMotionStatePriority`: work beats attention, and attention beats a face at rest. A failed face asks like one at
    /// rest until its one head shake is over.
    var priority: Int {
        switch self {
        case .reading, .working: 3
        case .waiting, .finished: 2
        case .idle, .sleeping, .failed: 1
        case .connecting: 0
        }
    }
}

/// A face that may move: what it says, where it sits and since when it works.
struct BotFaceMotionRequest: Equatable, Sendable {
    /// `FACE_MOTION_RANK`.
    enum Place: Int, Sendable {
        case list = 1, header = 2
        /// The large face of a screen, before the same bot's small one in the header.
        case hero = 3
        /// The face a sheet is about: a preview, the first connection. It moves for as long as it is seen, so no face behind
        /// the sheet does.
        case sheet = 100
    }

    var state: BotFaceMotionState
    var place: Place
    var since: Date?
    /// What the shared state function reads besides `state`. Without it a face can only read, work, wait, connect and rest.
    var facts: BotFaceFacts?
    /// It played its last move for this state and leaves the screen to the others until a finger wants it.
    var waitsForTouch = false

    var rank: Int { state.priority * 10 + place.rawValue }

    /// The claim for the state the face shows now. New facts alone do not make it a newer claim.
    func claim(showing shown: BotFaceMotionState, hasShaken: Bool = false) -> Self {
        Self(state: shown, place: place, since: since, waitsForTouch: shown == .failed && hasShaken)
    }
}

/// One moving face per screen (`createFaceMotionArbiter`): the one under the person's finger, else the highest rank, then
/// the work that started last, then the face that asked last.
@MainActor
@Observable
final class BotFaceMotionArbiter {
    static let shared = BotFaceMotionArbiter()

    private struct Claim { let rank: Int; let since: Date; let order: Int; let waitsForTouch: Bool }

    private(set) var owner: UUID?
    @ObservationIgnored private var claims: [UUID: Claim] = [:]
    @ObservationIgnored private var order = 0
    @ObservationIgnored private var touched: UUID?
    @ObservationIgnored private var letGo: Task<Void, Never>?
    /// How long a touched face keeps the screen after the last input.
    @ObservationIgnored private let touchHold: Duration

    init(touchHold: Duration = .seconds(3)) { self.touchHold = touchHold }

    /// Nil gives the claim up.
    func claim(_ request: BotFaceMotionRequest?, for face: UUID) {
        if let request {
            order += 1
            claims[face] = Claim(rank: request.rank, since: request.since ?? .distantPast, order: order, waitsForTouch: request.waitsForTouch)
        } else if claims.removeValue(forKey: face) == nil {
            return
        }
        settle()
    }

    /// The person touches this face. It has the screen until `touchHold` after `isDown` turned false. A face that may not
    /// move now gets nothing.
    func touch(_ face: UUID, isDown: Bool) {
        guard claims[face] != nil else { return }
        letGo?.cancel()
        letGo = nil
        touched = face
        settle()
        guard !isDown else { return }
        letGo = Task { [weak self, touchHold] in
            try? await Task.sleep(for: touchHold)
            guard !Task.isCancelled, let self else { return }
            touched = nil
            settle()
        }
    }

    private func settle() {
        if let touched, claims[touched] == nil {
            self.touched = nil
            letGo?.cancel()
        }
        let next = touched ?? claims.filter { !$0.value.waitsForTouch }.max {
            ($0.value.rank, $0.value.since, $0.value.order) < ($1.value.rank, $1.value.since, $1.value.order)
        }?.key
        if owner != next { owner = next }
    }
}
