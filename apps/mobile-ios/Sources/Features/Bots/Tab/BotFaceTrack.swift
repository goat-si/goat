import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The state a face shows over time. The shared Rust function decides it, with the hold between two states, the four
/// seconds of `finished` and the sleep after two quiet hours.
struct BotFaceTrack: Equatable {
    var shown: BotFaceMotionState
    /// When to ask again with nothing new. Nil when only news change the face.
    var wakeAt: Date?
    fileprivate var lockedUntil: Int64 = .min
    /// `FACE_HOLD_MS` of the shared function.
    private static let hold: Int64 = 1200

    /// Pass the last answer as `previous`, or nil for a face that just appeared.
    static func next(after previous: BotFaceTrack?, for request: BotFaceMotionRequest, now: Date = Date()) -> BotFaceTrack {
        // Without facts these three have no times to follow: the caller says when they start and end.
        if request.facts == nil, [.failed, .finished, .sleeping].contains(request.state) {
            return BotFaceTrack(shown: request.state)
        }
        #if canImport(GoatClientCore)
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        let conversation = request.facts?.conversation
        // A queued message counts as being read for a while.
        let readingUntil = conversation?.queuedAt.flatMap { botFaceReadingUntil(latestPersonMessageAt: $0) }.flatMap { $0 > nowMs ? $0 : nil }
        let input = FfiBotFaceInput(
            activity: request.state == .reading || readingUntil != nil ? .reading : request.state == .working ? .working : nil,
            waitingCount: request.state == .waiting ? 1 : 0,
            shell: conversation.map(FfiBotFaceShell.init),
            tasks: request.facts?.work.map(FfiBotFaceTasks.init),
            connecting: request.state == .connecting || request.facts?.isConnecting == true
        )
        let track = botFaceAdvanceState(
            previous: previous.map {
                // A hold that ends later than any hold can was made before the clock was set back.
                FfiBotFaceTrack(shown: $0.shown.shared, lockedUntil: $0.lockedUntil > nowMs + hold ? nowMs : $0.lockedUntil, wakeAt: nil)
            },
            input: input, nowMs: nowMs
        )
        let wakeAt = [track.wakeAt, readingUntil].compactMap { $0 }.min()
        return BotFaceTrack(
            shown: BotFaceMotionState(track.shown), wakeAt: wakeAt.map { Date(timeIntervalSince1970: Double($0) / 1000) },
            lockedUntil: track.lockedUntil
        )
        #else
        return BotFaceTrack(shown: request.state)
        #endif
    }
}

#if canImport(GoatClientCore)
extension BotFaceMotionState {
    init(_ state: FfiBotFaceState) {
        self = switch state {
        case .idle: .idle
        case .reading: .reading
        case .working: .working
        case .connecting: .connecting
        case .waiting: .waiting
        case .failed: .failed
        case .finished: .finished
        case .sleeping: .sleeping
        }
    }

    var shared: FfiBotFaceState {
        switch self {
        case .idle: .idle
        case .reading: .reading
        case .working: .working
        case .connecting: .connecting
        case .waiting: .waiting
        case .failed: .failed
        case .finished: .finished
        case .sleeping: .sleeping
        }
    }
}

private extension FfiBotFaceShell {
    init(_ conversation: BotFaceFacts.Conversation) {
        self.init(
            status: conversation.status,
            activityRunStatus: conversation.runStatus,
            latestRunStartHeld: false,
            pendingRequest: conversation.isAsking ? FfiBotFaceRequest(kind: "user_input", blocking: true) : nil,
            latestRunCompletedAt: conversation.completedAt,
            latestVisibleMessageAt: conversation.messageAt,
            latestUserMessageAt: conversation.userMessageAt,
            createdAt: conversation.createdAt
        )
    }
}

private extension FfiBotFaceTasks {
    init(_ work: BotFaceFacts.Work) {
        self.init(
            waiting: work.isWaiting ? 1 : 0, active: work.isActive ? 1 : 0,
            ended: work.ended.map { FfiBotFaceTaskEnd(status: $0.didFail ? .failed : $0.wasStopped ? .cancelled : .completed, at: $0.at) }
        )
    }
}
#endif
