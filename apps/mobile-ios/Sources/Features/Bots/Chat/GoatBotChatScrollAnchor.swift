import CoreGraphics
import Foundation

/// Coarse scroll geometry snapshot for `GoatBotChatView` bottom-anchoring (`ThreadFeedScrollView` parity).
struct GoatBotFeedScrollGeometry: Equatable, Sendable {
    let roundedContentHeight: Int
    let roundedViewportHeight: Int
    let nearBottom: Bool
    let contentFits: Bool
    let topFadeBucket: UInt8

    static func measure(
        offsetY: CGFloat,
        containerHeight: CGFloat,
        contentHeight: CGFloat,
        insetTop: CGFloat = 0,
        insetBottom: CGFloat
    ) -> GoatBotFeedScrollGeometry {
        let safeContainer = containerHeight.isFinite ? max(0, containerHeight) : 0
        let safeContent = contentHeight.isFinite ? max(0, contentHeight) : 0
        let safeInsetTop = insetTop.isFinite ? max(0, insetTop) : 0
        let safeInsetBottom = insetBottom.isFinite ? max(0, insetBottom) : 0
        let contentFits = safeContainer > 0 && safeContent + safeInsetTop + safeInsetBottom <= safeContainer + 1
        let maxOffset = max(0, safeContent - safeContainer + safeInsetBottom)
        let nearBottom = contentFits || (offsetY.isFinite && offsetY >= maxOffset - 48)
        let topScrolled = offsetY.isFinite ? max(0, offsetY + safeInsetTop) : 0
        let bucket: UInt8 = topScrolled <= 0.5 ? 0 : (topScrolled < ThreadFeedTopEdgeFadeOverlay.fadeHeight ? 1 : 2)
        return GoatBotFeedScrollGeometry(
            roundedContentHeight: Int(safeContent.rounded()),
            roundedViewportHeight: Int(safeContainer.rounded()),
            nearBottom: nearBottom,
            contentFits: contentFits,
            topFadeBucket: bucket
        )
    }
}

/// Bottom-anchoring state machine for `GoatBotChatView` preventing 15-page main-bot `LazyVStack`
/// height-estimation passes from falsely clearing `isFollowingBottom` or entering scroll-anchor
/// oscillation loops during active thinking/streaming.
struct GoatBotFeedAnchorState: Equatable, Sendable {
    static let maxConsecutiveUnsettledAnchors = 6
    var isFollowingBottom: Bool = true
    var userScrolling: Bool = false
    var lastAnchoredKey: String?
    var consecutiveUnsettledAnchors: Int = 0

    mutating func beginLanding(key: String) -> Bool {
        guard lastAnchoredKey != key else { return false }
        lastAnchoredKey = key
        isFollowingBottom = true
        consecutiveUnsettledAnchors = 0
        return true
    }

    mutating func resetForChatSwitch() {
        isFollowingBottom = true
        userScrolling = false
        lastAnchoredKey = nil
        consecutiveUnsettledAnchors = 0
    }

    /// Releases bottom-following before a programmatic jump up (such as tapping the `"N new messages"`
    /// unread pill) so `handleGeometryChange` does not immediately pull the user back to the bottom (`R2 P1-1`).
    mutating func releaseBottomFollowForJump() {
        isFollowingBottom = false
        consecutiveUnsettledAnchors = 0
    }

    mutating func handleScrollPhase(interacting: Bool, decelerating: Bool) {
        userScrolling = interacting || decelerating
        if interacting {
            consecutiveUnsettledAnchors = 0
        }
    }

    /// Processes a scroll geometry update and returns `true` when the view must re-invoke `proxy.scrollTo`
    /// to stay anchored at the latest bottom cells (e.g. while `LazyVStack` measures a 15-page history).
    /// Suppresses sub-2pt layout jitter and caps consecutive non-growth retries so SwiftUI `LazyVStack`
    /// never enters a blank-viewport scroll-anchor oscillation loop during thinking/streaming.
    mutating func handleGeometryChange(
        old: GoatBotFeedScrollGeometry?,
        new: GoatBotFeedScrollGeometry
    ) -> Bool {
        if new.nearBottom || new.contentFits {
            isFollowingBottom = true
            consecutiveUnsettledAnchors = 0
        } else if userScrolling {
            isFollowingBottom = false
            consecutiveUnsettledAnchors = 0
            return false
        }

        guard isFollowingBottom, !userScrolling else { return false }
        let heightChanged = old.map {
            abs($0.roundedContentHeight - new.roundedContentHeight) >= 2
                || abs($0.roundedViewportHeight - new.roundedViewportHeight) >= 2
        } ?? true

        if heightChanged {
            consecutiveUnsettledAnchors = 0
            // When already near bottom and content fits, no imperative scrollTo is needed.
            if new.contentFits { return false }
            return true
        }
        if !new.nearBottom && !new.contentFits {
            guard consecutiveUnsettledAnchors < Self.maxConsecutiveUnsettledAnchors else { return false }
            consecutiveUnsettledAnchors += 1
            return true
        }
        return false
    }
}

/// Non-observable scroll bookkeeping owned by `GoatBotChatView` so 120Hz scroll-geometry updates
/// never trigger SwiftUI body invalidations mid-layout (`ThreadFeedScrollTracker` parity).
@MainActor
final class GoatBotFeedScrollTracker {
    var anchor = GoatBotFeedAnchorState()
    var lastScrollWorkItem: Task<Void, Never>?
    var viewportHeight: CGFloat = 0
    var contentFits: Bool = true
    var lastDividerFrame: CGRect?

    func cancelPendingScroll() {
        lastScrollWorkItem?.cancel()
        lastScrollWorkItem = nil
    }
}
