import Foundation

/// RN `createThreadFeedReturnTracker` (`useThreadFeedReturnLanding.ts:52-121`): a person who comes back to a thread, from
/// another app or another screen, sees the newest message when something arrived while they were away, also when the
/// refresh brings it a moment after they return. A person who scrolled up to read and finds nothing new keeps their place.
/// RN's `jumping` input has no counterpart: a native jump to the end is one assignment, never in flight.
@MainActor
final class ThreadFeedReturnTracker {
    enum AwayReason { case app, screen }

    /// RN `THREAD_FEED_RETURN_SETTLE_MS`: how long a return still waits for rows once the thread caught up.
    static let settleSeconds: TimeInterval = 1.5

    private let clock: any ThreadFocusClock
    private let tail: () -> String
    private let catchingUp: () -> Bool
    private let landAtLatest: () -> Void
    private var awayFromApp = false
    private var awayFromScreen = false
    private var leftAt: String?
    private var pending: String?
    private var settleTimer: ThreadFocusTimer?

    init(
        clock: any ThreadFocusClock,
        tail: @escaping () -> String,
        catchingUp: @escaping () -> Bool,
        landAtLatest: @escaping () -> Void
    ) {
        self.clock = clock
        self.tail = tail
        self.catchingUp = catchingUp
        self.landAtLatest = landAtLatest
    }

    /// RN `threadFeedTailSignature`: the last row, and the latest message's length (a streamed message grows). Native rows are
    /// messages with their tool calls inside, and the working row follows a streaming run, so those stand for RN's last row.
    static func tailSignature(
        lastMessageID: String?,
        lastMessageLength: Int,
        toolCallCount: Int = 0,
        isWorking: Bool = false
    ) -> String {
        guard let lastMessageID else { return "" }
        return "\(lastMessageID)|\(lastMessageID):\(lastMessageLength)|tools:\(toolCallCount)|\(isWorking ? "working" : "idle")"
    }

    static func tailSignature(_ viewModel: ThreadDetailViewModel) -> String {
        guard let last = viewModel.messages.last else { return "" }
        let streamed = last.id == viewModel.streamingTailMessageID ? viewModel.streamingTailText.count : 0
        return tailSignature(
            lastMessageID: last.id,
            lastMessageLength: max(last.body.count, streamed),
            toolCallCount: last.toolCalls.count,
            isWorking: viewModel.isStreamingActive
        )
    }

    /// Opening the thread is a return: the rows it had show first and the refresh follows.
    func open() { arm(tail()) }

    func leave(_ reason: AwayReason) {
        let wasAway = isAway
        setAway(reason, true)
        if wasAway { return }
        cancel()
        leftAt = tail()
    }

    func returned(_ reason: AwayReason) {
        setAway(reason, false)
        guard !isAway, let left = leftAt else { return }
        leftAt = nil
        if tail() != left {
            land()
        } else {
            arm(left)
        }
    }

    func tailChanged() {
        guard let pending, !isAway, tail() != pending else { return }
        land()
    }

    func catchingUpChanged() { settle() }

    /// The person scrolled, sent or jumped: their own move wins over the return.
    func cancel() {
        pending = nil
        leftAt = nil
        clearSettle()
    }

    private var isAway: Bool { awayFromApp || awayFromScreen }

    private func setAway(_ reason: AwayReason, _ away: Bool) {
        switch reason {
        case .app: awayFromApp = away
        case .screen: awayFromScreen = away
        }
    }

    private func arm(_ tail: String) {
        pending = tail
        settle()
    }

    private func land() {
        cancel()
        landAtLatest()
    }

    /// The return window ends a moment after the thread has caught up, with nothing new.
    private func settle() {
        clearSettle()
        guard pending != nil, !catchingUp() else { return }
        settleTimer = clock.schedule(after: Self.settleSeconds) { [weak self] in
            self?.settleTimer = nil
            self?.pending = nil
        }
    }

    private func clearSettle() {
        settleTimer?.cancel()
        settleTimer = nil
    }
}
