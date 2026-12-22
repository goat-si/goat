import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Pure width-constrained intrinsic sizing policy for `SelectableMarkdownTextView`.
/// Ensures strictly positive SwiftUI layout flexibility (`minWidth < maxWidth`) so `HStack`/`VStack`
/// NEVER crush prose to 50% width, while allowing assistant prose to span 100% of viewport width
/// and user message bubbles (`shrinkWrapsWidth: true`) to hug short messages without clipping.
enum SelectableMarkdownSizing {
    static let maxMeasureWidth: CGFloat = 4_096
    /// Dedicated size cache for user-message prose rendered with inline token highlights (`.medium` weight
    /// token glyphs can wrap differently from unhighlighted prose; keeps `SelectableMarkdownSizeCache.shared`
    /// collision-free without modifying `SelectableMarkdownSizeCacheKey`).
    @MainActor static let highlightedSizeCache = SelectableMarkdownSizeCache(capacity: 512)

    static func resolveSize(
        proposal: ProposedViewSize,
        fallbackWidth: CGFloat = 390,
        shrinkWrapsWidth: Bool,
        measure: (CGFloat) -> CGSize
    ) -> CGSize {
        let safeFallback = (fallbackWidth.isFinite && fallbackWidth > 0)
            ? min(maxMeasureWidth, max(1, fallbackWidth))
            : 390

        guard let proposedWidth = proposal.width, !proposedWidth.isNaN else {
            let fit = measure(safeFallback)
            let width = min(safeFallback, max(1, finiteCeil(fit.width)))
            return CGSize(width: width, height: finiteCeil(fit.height))
        }

        if proposedWidth <= 0 {
            let fit = measure(safeFallback)
            return CGSize(width: 1, height: finiteCeil(fit.height))
        }

        if !proposedWidth.isFinite {
            let fit = measure(maxMeasureWidth)
            let width = min(maxMeasureWidth, max(1, finiteCeil(fit.width)))
            return CGSize(width: width, height: finiteCeil(fit.height))
        }

        let targetWidth = min(maxMeasureWidth, max(1, proposedWidth))
        let fit = measure(targetWidth)
        let baseHeight = finiteCeil(fit.height)

        if shrinkWrapsWidth {
            let naturalWidth = finiteCeil(fit.width)
            let paddedWidth = min(targetWidth, max(1, naturalWidth + 1))
            if paddedWidth < targetWidth {
                let remeasured = measure(paddedWidth)
                return CGSize(width: paddedWidth, height: max(baseHeight, finiteCeil(remeasured.height)))
            }
            return CGSize(width: targetWidth, height: baseHeight)
        }

        return CGSize(width: targetWidth, height: baseHeight)
    }

    static func widthBucket(
        proposal: ProposedViewSize,
        fallbackWidth: CGFloat = 390
    ) -> (bucket: Int, finiteTargetWidth: CGFloat?) {
        let safeFallback = (fallbackWidth.isFinite && fallbackWidth > 0)
            ? min(maxMeasureWidth, max(1, fallbackWidth))
            : 390
        let fallbackQuarterPt = max(1, Int((safeFallback * 4).rounded()))
        guard let proposedWidth = proposal.width, !proposedWidth.isNaN else {
            return (-fallbackQuarterPt, nil)
        }
        if proposedWidth <= 0 {
            return (-10_000_000 - fallbackQuarterPt, nil)
        }
        if !proposedWidth.isFinite {
            return (Int.max, nil)
        }
        let targetWidth = min(maxMeasureWidth, max(1, proposedWidth))
        let bucket = max(1, Int((targetWidth * 4).rounded()))
        return (bucket, targetWidth)
    }

    @MainActor
    static func resolveSizeCached(
        cacheKey: ThreadMarkdownProseCacheKey,
        proposal: ProposedViewSize,
        fallbackWidth: CGFloat = 390,
        shrinkWrapsWidth: Bool,
        cache: SelectableMarkdownSizeCache = .shared,
        measure: (CGFloat) -> CGSize
    ) -> CGSize {
        let (bucket, finiteTargetWidth) = widthBucket(proposal: proposal, fallbackWidth: fallbackWidth)
        let key = SelectableMarkdownSizeCacheKey(
            proseCacheKey: cacheKey,
            widthBucket: bucket,
            shrinkWrapsWidth: shrinkWrapsWidth
        )
        if let cached = cache.get(key) {
            if let targetWidth = finiteTargetWidth {
                let resolvedWidth = shrinkWrapsWidth ? min(targetWidth, cached.width) : targetWidth
                return CGSize(width: resolvedWidth, height: cached.height)
            }
            return cached
        }
        let computed = resolveSize(
            proposal: proposal,
            fallbackWidth: fallbackWidth,
            shrinkWrapsWidth: shrinkWrapsWidth,
            measure: measure
        )
        // Never poison the size cache with a zero-height result (e.g. transiently unlaid-out TextKit 2 frame).
        if computed.height > 0 {
            cache.set(key, value: computed)
        }
        return computed
    }

    private static func finiteCeil(_ value: CGFloat) -> CGFloat {
        (value.isFinite && value >= 0) ? ceil(value) : 0
    }
}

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
