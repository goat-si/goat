import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// Bounded `@MainActor` reuse pool (default max 24 views) for `SelectableMarkdownTextView` so
/// SwiftUI `LazyVStack` scroll-out / scroll-in cycles recycle warm `GoatSelectableProseUITextView`
/// + TextKit 2 `NSTextLayoutManager` instances instead of allocating new views on every row.
@MainActor
final class GoatSelectableProseViewPool<ViewObject: AnyObject> {
    static var defaultCapacity: Int { 24 }

    let capacity: Int
    private var available: [ViewObject] = []
    private var hits: Int = 0
    private var misses: Int = 0
    private var observerTokens: [CacheNotificationToken] = []

    init(capacity: Int = GoatSelectableProseViewPool.defaultCapacity) {
        self.capacity = max(1, capacity)
        #if canImport(UIKit)
        let memToken = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.trimMemory()
            }
        }
        observerTokens.append(CacheNotificationToken(memToken))
        #endif
        let trimToken = NotificationCenter.default.addObserver(
            forName: .goatVolatileCachesShouldTrim,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.trimMemory()
            }
        }
        observerTokens.append(CacheNotificationToken(trimToken))
    }

    var count: Int { available.count }

    /// Dequeues a warm recycled view if available, otherwise allocates one with `factory`.
    func dequeueOrCreate(_ factory: () -> ViewObject) -> ViewObject {
        if let reused = available.popLast() {
            hits += 1
            return reused
        }
        misses += 1
        return factory()
    }

    /// Returns a reset view to the pool if below `capacity` and not already pooled.
    /// Returns `true` when accepted into the pool, `false` when dropped (at cap or duplicate).
    @discardableResult
    func recycle(_ view: ViewObject) -> Bool {
        guard available.count < capacity else { return false }
        guard !available.contains(where: { $0 === view }) else { return false }
        available.append(view)
        return true
    }

    func stats() -> (hits: Int, misses: Int, count: Int) {
        (hits, misses, available.count)
    }

    func trimMemory() {
        available.removeAll()
    }

    func reset() {
        available.removeAll()
        hits = 0
        misses = 0
    }
}

#if canImport(UIKit)
/// Shared UIKit `GoatSelectableProseUITextView` pool (max 24 views, cleared on memory warning / `trimMemory()`).
typealias GoatSelectableProseUITextViewPool = GoatSelectableProseViewPool<GoatSelectableProseUITextView>

extension GoatSelectableProseViewPool where ViewObject == GoatSelectableProseUITextView {
    static let shared = GoatSelectableProseUITextViewPool(capacity: 24)
}
#endif
