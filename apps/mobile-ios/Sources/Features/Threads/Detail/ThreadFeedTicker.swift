#if canImport(UIKit)
import UIKit

/// Calls back once in each display frame while it runs. The run loop holds the display link, and the link holds only a small
/// object that does not hold the ticker. So a feed that goes away takes its link along.
@MainActor
final class ThreadFeedTicker {
    @MainActor
    private final class Target: NSObject {
        weak var ticker: ThreadFeedTicker?

        @objc func tick(_ link: CADisplayLink) {
            guard let ticker else { return link.invalidate() }
            ticker.onTick()
        }
    }

    private var link: CADisplayLink?
    var onTick: @MainActor () -> Void = {}

    var isRunning: Bool { link != nil }

    func start() {
        guard link == nil else { return }
        let target = Target()
        target.ticker = self
        let link = CADisplayLink(target: target, selector: #selector(Target.tick))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    func stop() {
        link?.invalidate()
        link = nil
    }
}
#endif
