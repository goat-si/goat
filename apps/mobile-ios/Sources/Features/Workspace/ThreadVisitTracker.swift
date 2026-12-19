import Foundation

/// RN `createThreadVisitTracker` (`packages/client-runtime/src/state/threadVisits.ts`), mounted by the thread screen while it shows
/// the thread (`ThreadDetailScreen.tsx:1227-1233`): showing the thread is one visit, and every later update of the shown thread
/// is visited too, at most every ten seconds while a run streams, at once when a run finished.
/// The native shell has no `lastVisitedAt`, so an update is new when its time is later than the last one visited.
@MainActor
final class ThreadVisitTracker {
    struct Shell: Equatable {
        var updatedAt: Date?
        var isRunning: Bool
    }

    /// RN `VISIT_DISPATCH_THROTTLE_MS`.
    static let throttleSeconds: TimeInterval = 10

    /// RN visits at the wake when it is later than the last update (`threadVisits.ts:139-146`).
    static func visitedAt(updatedAt: Date?, wokeAt: Date?) -> Date? {
        switch (updatedAt, wokeAt) {
        case let (update?, wake?): max(update, wake)
        case let (update?, nil): update
        case let (nil, wake?): wake
        case (nil, nil): nil
        }
    }

    private let clock: any ThreadFocusClock
    private let visit: @MainActor (Shell) async -> Bool
    private var active = false
    private var openPending = false
    private var lastShell: Shell?
    private var lastDispatchedUpdatedAt: Date?
    private var lastDispatchAt: Date?
    private var timer: ThreadFocusTimer?

    /// `visit` records the visit for a shell and reports whether the host took it.
    init(clock: any ThreadFocusClock, visit: @escaping @MainActor (Shell) async -> Bool) {
        self.clock = clock
        self.visit = visit
    }

    /// The thread is shown: one visit, as soon as its shell is there.
    func start(_ shell: Shell?) {
        guard !active else { return }
        active = true
        openPending = true
        onShell(shell)
    }

    func shellChanged(_ shell: Shell?) { onShell(shell) }

    func stop() {
        active = false
        clearTimer()
    }

    private func onShell(_ shell: Shell?) {
        clearTimer()
        guard active, let shell else { return }
        let previous = lastShell
        lastShell = shell
        if openPending {
            openPending = false
            dispatch(shell)
            return
        }
        guard let updatedAt = shell.updatedAt else { return }
        if let visited = lastDispatchedUpdatedAt, updatedAt <= visited { return }
        let finishedRun = previous?.isRunning == true && !shell.isRunning
        let elapsed = lastDispatchAt.map { clock.now.timeIntervalSince($0) } ?? .infinity
        if finishedRun || elapsed >= Self.throttleSeconds {
            dispatch(shell)
            return
        }
        timer = clock.schedule(after: Self.throttleSeconds - elapsed) { [weak self] in
            guard let self, self.active, let shell = self.lastShell else { return }
            self.dispatch(shell)
        }
    }

    private func dispatch(_ shell: Shell) {
        clearTimer()
        let before = lastDispatchedUpdatedAt
        lastDispatchedUpdatedAt = shell.updatedAt ?? before
        lastDispatchAt = clock.now
        Task { @MainActor [weak self] in
            guard let self else { return }
            let recorded = await self.visit(shell)
            guard !recorded, self.active, self.lastDispatchedUpdatedAt == (shell.updatedAt ?? before) else { return }
            // Not recorded: the next update of the thread tries again (RN retries a rejected visit later).
            self.lastDispatchedUpdatedAt = before
        }
    }

    private func clearTimer() {
        timer?.cancel()
        timer = nil
    }
}
