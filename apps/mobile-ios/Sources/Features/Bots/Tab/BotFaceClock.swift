#if canImport(UIKit)
import QuartzCore
import UIKit

/// The one frame clock of a moving face. It runs only while the picture changes: at rest the display link is paused and a
/// single timer wakes it.
@MainActor
final class BotFaceClock: NSObject {
    /// Moves the face by this many milliseconds and says how long its picture then stays the same, 0 while it moves and
    /// infinite when it rests until something new happens.
    private let step: (Double) -> Double
    private var link: CADisplayLink?
    private var alarm: DispatchWorkItem?
    /// The moment the face was last moved to.
    private var reached: CFTimeInterval = 0

    /// Display frames since the clock started, for tests and measurements.
    private(set) var ticks = 0
    var isRunning: Bool { link != nil }
    var isTicking: Bool { link.map { !$0.isPaused } ?? false }
    var isWaiting: Bool { alarm != nil }

    init(step: @escaping (Double) -> Double) { self.step = step }

    func start(framesPerSecond: Int) {
        guard link == nil else { return }
        reached = CACurrentMediaTime()
        let link = CADisplayLink(target: Relay(self), selector: #selector(Relay.tick))
        let rate = Float(min(60, max(1, framesPerSecond)))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: min(rate, 30), maximum: rate, preferred: rate)
        // A list that scrolls goes on moving its face.
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    func stop() {
        cancelAlarm()
        link?.invalidate()
        link = nil
    }

    /// Something new happened. The time the face rested is told to the engine first, so it counts as rest.
    func wake(_ change: () -> Void) {
        guard let link else { return change() }
        if link.isPaused { move(to: CACurrentMediaTime()) }
        change()
        cancelAlarm()
        link.isPaused = false
    }

    fileprivate func tick(_ link: CADisplayLink) {
        ticks += 1
        let rest = move(to: link.targetTimestamp)
        guard rest > 0 else { return }
        link.isPaused = true
        cancelAlarm()
        guard rest.isFinite else { return }
        let alarm = DispatchWorkItem { [weak self] in
            self?.alarm = nil
            self?.link?.isPaused = false
        }
        self.alarm = alarm
        DispatchQueue.main.asyncAfter(deadline: .now() + rest / 1000, execute: alarm)
    }

    @discardableResult
    private func move(to time: CFTimeInterval) -> Double {
        let elapsed = max(0, time - reached) * 1000
        reached = max(reached, time)
        return step(elapsed)
    }

    private func cancelAlarm() {
        alarm?.cancel()
        alarm = nil
    }

    /// A display link keeps its target alive, so the target is not the clock.
    @MainActor
    private final class Relay: NSObject {
        private weak var clock: BotFaceClock?
        init(_ clock: BotFaceClock) { self.clock = clock }

        @objc func tick(_ link: CADisplayLink) {
            guard let clock else { return link.invalidate() }
            clock.tick(link)
        }
    }
}
#endif
