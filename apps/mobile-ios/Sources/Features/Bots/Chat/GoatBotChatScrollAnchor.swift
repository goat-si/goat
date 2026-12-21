import CoreGraphics
import Foundation

/// Coarse scroll geometry snapshot for `GoatBotChatView` bottom-anchoring (`ThreadFeedScrollView` parity).
struct GoatBotFeedScrollGeometry: Equatable, Sendable {
    let roundedContentHeight: Int
    let roundedViewportHeight: Int
    let nearBottom: Bool
    let contentFits: Bool

    static func measure(
        offsetY: CGFloat,
        containerHeight: CGFloat,
        contentHeight: CGFloat,
        insetBottom: CGFloat
    ) -> GoatBotFeedScrollGeometry {
        let safeContainer = containerHeight.isFinite ? max(0, containerHeight) : 0
        let safeContent = contentHeight.isFinite ? max(0, contentHeight) : 0
        let safeInsetBottom = insetBottom.isFinite ? max(0, insetBottom) : 0
        let contentFits = safeContent <= safeContainer + 1
        let maxOffset = max(0, safeContent - safeContainer + safeInsetBottom)
        let nearBottom = contentFits || (offsetY.isFinite && offsetY >= maxOffset - 48)
        return GoatBotFeedScrollGeometry(
            roundedContentHeight: Int(safeContent.rounded()),
            roundedViewportHeight: Int(safeContainer.rounded()),
            nearBottom: nearBottom,
            contentFits: contentFits
        )
    }
}

/// Bottom-anchoring state machine for `GoatBotChatView` preventing 15-page main-bot `LazyVStack`
/// height-estimation passes from falsely clearing `isFollowingBottom` before the user ever scrolls.
struct GoatBotFeedAnchorState: Equatable, Sendable {
    var isFollowingBottom: Bool = true
    var userScrolling: Bool = false
    var lastAnchoredKey: String?

    mutating func beginLanding(key: String) -> Bool {
        guard lastAnchoredKey != key else { return false }
        lastAnchoredKey = key
        isFollowingBottom = true
        return true
    }

    mutating func resetForChatSwitch() {
        isFollowingBottom = true
        userScrolling = false
        lastAnchoredKey = nil
    }

    mutating func handleScrollPhase(interacting: Bool, decelerating: Bool) {
        userScrolling = interacting || decelerating
    }

    /// Processes a scroll geometry update and returns `true` when the view must re-invoke `proxy.scrollTo`
    /// to stay anchored at the latest bottom cells (e.g. while `LazyVStack` measures a 15-page history).
    mutating func handleGeometryChange(
        old: GoatBotFeedScrollGeometry?,
        new: GoatBotFeedScrollGeometry
    ) -> Bool {
        if new.nearBottom || new.contentFits {
            isFollowingBottom = true
        } else if userScrolling {
            isFollowingBottom = false
            return false
        }

        guard isFollowingBottom, !userScrolling else { return false }
        let heightChanged = old.map {
            $0.roundedContentHeight != new.roundedContentHeight
                || $0.roundedViewportHeight != new.roundedViewportHeight
        } ?? true
        return heightChanged || (!new.nearBottom && !new.contentFits)
    }
}
