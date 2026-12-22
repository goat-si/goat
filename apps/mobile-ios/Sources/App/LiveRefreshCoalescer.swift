import Foundation

/// Debounces and serializes live-event refreshes WITHOUT cancelling an already in-flight refresh
/// Task (preventing `CancellationError` from cancelling mid-flight `refreshSilently()` RPCs on send).
@MainActor
public final class LiveRefreshCoalescer {
    private var debounceTask: Task<Void, Never>?
    private var inFlightTask: Task<Void, Never>?
    private var pendingFollowUp: (@MainActor () async -> Void)?
    private var burstStart: ContinuousClock.Instant?
    private var lastFinishedAt: ContinuousClock.Instant?
    private let minIntervalMs: UInt64

    /// `minIntervalMs` is the shortest rest between two passes. The first event after a quiet spell still runs after
    /// `debounceMs`; under a constant stream the passes are spaced and each one reads everything that arrived.
    public init(minIntervalMs: UInt64 = 0) {
        self.minIntervalMs = minIntervalMs
    }

    private func remainingRestMs(at now: ContinuousClock.Instant) -> UInt64 {
        guard minIntervalMs > 0, let lastFinishedAt else { return 0 }
        let rest = lastFinishedAt.advanced(by: .milliseconds(minIntervalMs)) - now
        guard rest > .zero else { return 0 }
        let parts = rest.components
        return UInt64(parts.seconds) * 1_000 + UInt64(parts.attoseconds / 1_000_000_000_000_000) + 1
    }

    /// Schedules `action` after `debounceMs` if idle (bounded by `maxWaitMs` so sustained bursts never starve),
    /// or queues a single coalesced follow-up pass if a prior refresh is already executing — never cancelling
    /// the in-flight refresh.
    public func schedule(
        debounceMs: UInt64,
        maxWaitMs: UInt64 = 250,
        action: @escaping @MainActor () async -> Void
    ) {
        if inFlightTask != nil {
            pendingFollowUp = action
            return
        }
        let now = ContinuousClock.now
        let start = burstStart ?? now
        burstStart = start
        let elapsedMs: UInt64 = {
            let comps = (now - start).components
            let secs = max(0, comps.seconds)
            let attos = max(0, comps.attoseconds)
            return UInt64(secs) * 1_000 + UInt64(attos / 1_000_000_000_000_000)
        }()
        let debounceWait = elapsedMs >= maxWaitMs ? 0 : min(debounceMs, maxWaitMs - elapsedMs)
        let remainingWait = max(debounceWait, remainingRestMs(at: now))
        debounceTask?.cancel()
        debounceTask = Task { @MainActor [weak self] in
            if remainingWait > 0 {
                try? await Task.sleep(for: .milliseconds(remainingWait))
            }
            guard let self, !Task.isCancelled else { return }
            self.debounceTask = nil
            self.burstStart = nil
            self.runSerialLoop(initial: action)
        }
    }

    private func runSerialLoop(initial: @escaping @MainActor () async -> Void) {
        inFlightTask = Task { @MainActor [weak self] in
            var next: (@MainActor () async -> Void)? = initial
            while let current = next {
                await current()
                guard let self else { break }
                self.lastFinishedAt = .now
                next = self.pendingFollowUp
                self.pendingFollowUp = nil
                if self.minIntervalMs > 0, let followUp = next {
                    self.inFlightTask = nil
                    self.schedule(debounceMs: 0, action: followUp)
                    return
                }
            }
            self?.inFlightTask = nil
        }
    }

    public func waitForIdle() async {
        while debounceTask != nil || inFlightTask != nil {
            if let task = debounceTask { await task.value }
            if let task = inFlightTask { await task.value }
        }
    }
}
