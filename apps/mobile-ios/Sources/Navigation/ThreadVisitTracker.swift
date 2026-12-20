import Foundation

/// RN `createThreadVisitTracker` (`packages/client-runtime/src/state/threadVisits.ts`), mounted by the thread screen while it shows
/// the thread (`ThreadDetailScreen.tsx:1227-1233`): showing the thread is one visit, and every later update of the shown thread
/// is visited too, at most every ten seconds while a run streams, at once when a run finished or a scheduled wake took
/// effect (`threadVisitTracker.ts:8-33`, `threadVisits.ts:139-203`).
/// The native shell has no `lastVisitedAt`, so an update is new when its time is later than the last one visited.
@MainActor
final class ThreadVisitTracker {
    struct Shell: Equatable {
        var updatedAt: Date?
        var isRunning: Bool
    }

    enum VisitResult {
        case recorded
        case failed
        /// The client does not serve the visit call: the tracker stops (the Threads tab offers no read action then either).
        case unsupported
    }

    /// RN `VISIT_DISPATCH_THROTTLE_MS`.
    static let throttleSeconds: TimeInterval = 10

    /// RN visits at the wake when it is later than the last update (`threadVisits.ts:139-146`).
    static func visitedAt(updatedAt: Date?, wokeAt: Date?) -> Date? {
        switch (updatedAt, wokeAt) {
        case let (update?, wake?): seconds(wake) > seconds(update) ? wake : update
        case let (update?, nil): update
        case let (nil, wake?): wake
        case (nil, nil): nil
        }
    }

    /// Times are compared as plain `TimeInterval`s: no `Comparable` witness of `Date` is involved. A keeper gate on an
    /// incrementally built stack crashed calling a null witness from the generic `Date.<=` here (#6737, pass 16).
    private static func seconds(_ date: Date) -> TimeInterval { date.timeIntervalSinceReferenceDate }

    private static func same(_ lhs: Date?, _ rhs: Date?) -> Bool {
        switch (lhs, rhs) {
        case let (left?, right?): seconds(left) == seconds(right)
        case (nil, nil): true
        default: false
        }
    }

    private let clock: any ThreadFocusClock
    private let visit: @MainActor (Date?) async -> VisitResult
    private var active = false
    private var openPending = false
    private var lastShell: Shell?
    private var wokeAt: Date?
    private var lastDispatchedAt: Date?
    private var lastDispatchTime: Date?
    private var timer: ThreadFocusTimer?

    /// False once stopped, also after the client reported it does not serve the visit call.
    var isActive: Bool { active }

    /// `visit` records a visit at the given time (nil: now) and reports how it went.
    init(clock: any ThreadFocusClock, visit: @escaping @MainActor (Date?) async -> VisitResult) {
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

    /// A scheduled wake took effect while the thread is shown (RN `wakeAwareVisitShell`).
    func woke(at wake: Date) {
        if let known = wokeAt, Self.seconds(known) >= Self.seconds(wake) { return }
        wokeAt = wake
        onShell(lastShell)
    }

    func stop() {
        active = false
        clearTimer()
    }

    private func onShell(_ shell: Shell?) {
        clearTimer()
        guard active, let shell else { return }
        let previous = lastShell
        lastShell = shell
        let visitTime = Self.visitedAt(updatedAt: shell.updatedAt, wokeAt: wokeAt)
        if openPending {
            openPending = false
            dispatch(at: visitTime)
            return
        }
        guard let visitTime else { return }
        if let visited = lastDispatchedAt, Self.seconds(visitTime) <= Self.seconds(visited) { return }
        let wakeIsLatest = wokeAt.map { wake in shell.updatedAt.map { Self.seconds(wake) > Self.seconds($0) } ?? true } ?? false
        let finishedRun = previous?.isRunning == true && !shell.isRunning
        let elapsed = lastDispatchTime.map { clock.now.timeIntervalSince($0) } ?? .infinity
        if finishedRun || wakeIsLatest || elapsed >= Self.throttleSeconds {
            dispatch(at: visitTime)
            return
        }
        timer = clock.schedule(after: Self.throttleSeconds - elapsed) { [weak self] in
            guard let self, self.active, let shell = self.lastShell else { return }
            self.dispatch(at: Self.visitedAt(updatedAt: shell.updatedAt, wokeAt: self.wokeAt))
        }
    }

    private func dispatch(at visitTime: Date?) {
        clearTimer()
        let before = lastDispatchedAt
        let dispatched = visitTime ?? before
        lastDispatchedAt = dispatched
        lastDispatchTime = clock.now
        Task { @MainActor [weak self] in
            guard let self else { return }
            let result = await self.visit(visitTime)
            switch result {
            case .recorded:
                return
            case .unsupported:
                self.stop()
            case .failed:
                // The next update of the thread tries again (RN retries a rejected visit later).
                if self.active, Self.same(self.lastDispatchedAt, dispatched) { self.lastDispatchedAt = before }
            }
        }
    }

    private func clearTimer() {
        timer?.cancel()
        timer = nil
    }
}
