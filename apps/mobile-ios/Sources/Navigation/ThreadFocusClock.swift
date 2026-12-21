import Foundation

/// A timer the thread screen's focus effects can cancel.
@MainActor
final class ThreadFocusTimer {
    private var onCancel: (() -> Void)?

    init(onCancel: @escaping () -> Void) {
        self.onCancel = onCancel
    }

    func cancel() {
        onCancel?()
        onCancel = nil
    }
}

/// Time for the thread screen's focus effects; tests move a manual clock.
@MainActor
protocol ThreadFocusClock: AnyObject {
    var now: Date { get }
    func schedule(after seconds: TimeInterval, _ action: @escaping @MainActor () -> Void) -> ThreadFocusTimer
}

@MainActor
final class ThreadFocusSystemClock: ThreadFocusClock {
    static let shared = ThreadFocusSystemClock()

    var now: Date { Date() }

    func schedule(after seconds: TimeInterval, _ action: @escaping @MainActor () -> Void) -> ThreadFocusTimer {
        let task = Task { @MainActor in
            try? await Task.sleep(nanoseconds: UInt64(max(0, seconds) * 1_000_000_000))
            guard !Task.isCancelled else { return }
            action()
        }
        return ThreadFocusTimer { task.cancel() }
    }
}
