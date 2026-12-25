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
    /// The feed asked for display frames. In the background it gets none, and goes on in the foreground.
    private var isWanted = false
    private var isInBackground = false
    private var observers: [CacheNotificationToken] = []
    var onTick: @MainActor () -> Void = {}

    var isRunning: Bool { link != nil }

    init() {
        observers = [(UIApplication.didEnterBackgroundNotification, true), (UIApplication.willEnterForegroundNotification, false)].map { name, isInBackground in
            CacheNotificationToken(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.moved(toBackground: isInBackground) }
            })
        }
    }

    private func moved(toBackground isInBackground: Bool) {
        self.isInBackground = isInBackground
        if isInBackground { endLink() } else if isWanted { start() }
    }

    func start() {
        isWanted = true
        guard link == nil, !isInBackground else { return }
        let target = Target()
        target.ticker = self
        let link = CADisplayLink(target: target, selector: #selector(Target.tick))
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    func stop() {
        isWanted = false
        endLink()
    }

    private func endLink() {
        link?.invalidate()
        link = nil
    }
}
#endif
