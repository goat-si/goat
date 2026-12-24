import CoreGraphics
import Foundation

/// Coarse scroll geometry snapshot for `GoatBotChatView` bottom-anchoring (`ThreadFeedScrollView` parity).
struct GoatBotFeedScrollGeometry: Equatable, Sendable {
    let roundedContentHeight: Int
    let roundedViewportHeight: Int
    let nearBottom: Bool
    let contentFits: Bool
    let topFadeBucket: UInt8
    /// Empty space below the last row fills the bottom of the viewport.
    var pastEnd = false
    /// Close to the first row, as in a thread.
    var nearTop = false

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
            topFadeBucket: bucket,
            pastEnd: ChatFeedEnd.isPastEnd(
                offsetY: offsetY, contentHeight: safeContent, containerHeight: safeContainer,
                insetTop: safeInsetTop, insetBottom: safeInsetBottom
            ),
            nearTop: offsetY.isFinite && offsetY + safeInsetTop <= 80
        )
    }
}

/// Bottom-anchoring state machine for `GoatBotChatView` preventing 15-page main-bot `LazyVStack`
/// height-estimation passes and disclosure expand/collapse shrinks from falsely clearing
/// `isFollowingBottom` or causing iOS 18/26 `LazyVStack` blank-viewport culling.
struct GoatBotFeedAnchorState: Equatable, Sendable {
    static let maxConsecutiveUnsettledAnchors = 6
    var isFollowingBottom: Bool = true {
        didSet { if !isFollowingBottom { hasLeftEnd = true } }
    }
    /// The chat stopped following and has not been back at its end since.
    private(set) var hasLeftEnd = false
    var userScrolling: Bool = false
    /// The chat moves away from where the reader left it with no finger on it, such as a VoiceOver page. Following
    /// resumes when it ends at the bottom.
    var isAnimatedScroll: Bool = false
    var lastAnchoredKey: String?
    var consecutiveUnsettledAnchors: Int = 0
    /// True while an inline disclosure (`GoatBotStepsMarkView`, collapsible bubble, proposal details)
    /// is expanding or collapsing so geometry callbacks do not fight `UIScrollView` offset or cull rows.
    var isDisclosureSettling: Bool = false
    /// True during a programmatic jump away from bottom (e.g. Find reveal) so initial near-bottom
    /// animation frames do not re-latch `isFollowingBottom = true` (`P2-3`).
    var isProgrammaticJumpSettling: Bool = false
    var disclosureSettleGeneration: UInt64 = 0

    mutating func beginLanding(key: String) -> Bool {
        guard lastAnchoredKey != key else { return false }
        lastAnchoredKey = key
        isFollowingBottom = true
        hasLeftEnd = false
        isAnimatedScroll = false
        consecutiveUnsettledAnchors = 0
        isDisclosureSettling = false
        isProgrammaticJumpSettling = false
        return true
    }

    mutating func resetForChatSwitch() {
        isFollowingBottom = true
        hasLeftEnd = false
        userScrolling = false
        isAnimatedScroll = false
        lastAnchoredKey = nil
        consecutiveUnsettledAnchors = 0
        isDisclosureSettling = false
        isProgrammaticJumpSettling = false
        disclosureSettleGeneration &+= 1
    }

    /// Marks the start of a disclosure expand/collapse inside the feed, suppressing mid-transition
    /// anchor jumps that trigger iOS 18/26 `LazyVStack` blank-white viewport culling.
    /// With `keepsPlace` the reader opened something to read it from here, so the chat stops following its end.
    @discardableResult
    mutating func beginDisclosureToggle(keepsPlace: Bool = false) -> UInt64 {
        if keepsPlace { isFollowingBottom = false }
        isDisclosureSettling = true
        isProgrammaticJumpSettling = false
        consecutiveUnsettledAnchors = 0
        disclosureSettleGeneration &+= 1
        return disclosureSettleGeneration
    }

    /// Ends disclosure settling when `generation` matches the latest toggle; returns `true` when
    /// the view should perform one gentle post-settle bottom clamp.
    mutating func finishDisclosureToggle(generation: UInt64, contentFits: Bool) -> Bool {
        guard generation == disclosureSettleGeneration else { return false }
        isDisclosureSettling = false
        consecutiveUnsettledAnchors = 0
        return isFollowingBottom && !userScrolling && !contentFits
    }

    /// Starts a programmatic jump away from bottom (e.g., Find reveal), holding `isFollowingBottom = false`
    /// across the jump animation so early near-bottom frames do not re-latch bottom follow (`P2-3`).
    @discardableResult
    mutating func beginProgrammaticJump() -> UInt64 {
        isFollowingBottom = false
        isProgrammaticJumpSettling = true
        consecutiveUnsettledAnchors = 0
        disclosureSettleGeneration &+= 1
        return disclosureSettleGeneration
    }

    mutating func finishProgrammaticJump(generation: UInt64) {
        guard generation == disclosureSettleGeneration else { return }
        isProgrammaticJumpSettling = false
    }

    /// Releases bottom-following before a programmatic jump up (such as tapping the `"N new messages"`
    /// unread pill) so `handleGeometryChange` does not immediately pull the user back to the bottom (`R2 P1-1`).
    mutating func releaseBottomFollowForJump() {
        isFollowingBottom = false
        consecutiveUnsettledAnchors = 0
    }

    /// Goes back to following the end, whatever held the chat elsewhere.
    mutating func followEnd() {
        isFollowingBottom = true
        isAnimatedScroll = false
        isDisclosureSettling = false
        isProgrammaticJumpSettling = false
        disclosureSettleGeneration &+= 1
        consecutiveUnsettledAnchors = 0
    }

    mutating func handleScrollPhase(interacting: Bool, decelerating: Bool) {
        userScrolling = interacting || decelerating
        if interacting {
            consecutiveUnsettledAnchors = 0
        }
    }

    /// An animated scroll began. The "N new" pill turns following back on before it scrolls to the end, so a chat that
    /// follows without having been back there is on its way down and keeps following. Any other animated scroll is the
    /// reader's. The offset cannot tell the two apart: it can be reported before the animation is.
    mutating func animatedScrollBegan() {
        isAnimatedScroll = !(isFollowingBottom && hasLeftEnd)
    }

    /// The animation can end before the chat reports its new offset, so where the reader ended up is read here.
    mutating func animatedScrollEnded(atEnd: Bool) {
        if isAnimatedScroll, !atEnd { isFollowingBottom = false }
        isAnimatedScroll = false
    }

    /// Processes a scroll geometry update and returns `true` when the view must re-invoke `proxy.scrollTo`
    /// to stay anchored at the latest bottom cells (e.g. while `LazyVStack` measures a 15-page history).
    /// Suppresses sub-2pt layout jitter, disclosure-collapse shrinks, and caps consecutive non-growth
    /// retries so SwiftUI `LazyVStack` never blanks the viewport.
    mutating func handleGeometryChange(
        old: GoatBotFeedScrollGeometry?,
        new: GoatBotFeedScrollGeometry
    ) -> Bool {
        if isProgrammaticJumpSettling {
            return false
        }
        if isDisclosureSettling {
            if new.contentFits {
                isFollowingBottom = true
            }
            return false
        }
        // Past the end is not the end: a chat that stopped following (Find holds a match) does not resume there.
        if (new.nearBottom || new.contentFits) && (isFollowingBottom || !new.pastEnd) {
            isFollowingBottom = true
            hasLeftEnd = false
            if !new.pastEnd { consecutiveUnsettledAnchors = 0 }
        } else if userScrolling || isAnimatedScroll {
            isFollowingBottom = false
            consecutiveUnsettledAnchors = 0
            return false
        }

        guard isFollowingBottom, !userScrolling, !isAnimatedScroll else { return false }
        if new.pastEnd {
            // "Near the bottom" from the far side: the chat is stranded in empty space below its last row.
            guard consecutiveUnsettledAnchors < Self.maxConsecutiveUnsettledAnchors else { return false }
            consecutiveUnsettledAnchors += 1
            return true
        }
        if let old, new.roundedContentHeight < old.roundedContentHeight {
            // Content shrank (e.g. collapsed row): never trigger an aggressive re-anchor storm while
            // UIScrollView clamps bounds, which triggers LazyVStack viewport culling on iOS 18/26.
            consecutiveUnsettledAnchors = 0
            return !new.nearBottom && !new.contentFits
        }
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
    var anchor = GoatBotFeedAnchorState() {
        didSet { if anchor.isFollowingBottom != oldValue.isFollowingBottom { latest.isFollowing = anchor.isFollowingBottom } }
    }
    /// Whether the button to the newest message shows.
    let latest = GoatBotLatestState()
    var lastScrollWorkItem: Task<Void, Never>?
    var disclosureSettleTask: Task<Void, Never>?
    var viewportHeight: CGFloat = 0
    var contentFits: Bool = true
    var lastDividerFrame: CGRect?
    /// Where the chat's last row really is.
    let tail = ChatFeedTail()
    /// Where the rows on screen are.
    let places = ThreadFeedRowPlaces()
    /// Holds the reader's place while rows above it are laid out again.
    private(set) lazy var placeKeeper: GoatBotFeedPlaceKeeper = {
        let keeper = GoatBotFeedPlaceKeeper(places: places)
        keeper.holds = { [weak self] in self.map { $0.isAtRest && !$0.anchor.isFollowingBottom } ?? false }
        keeper.follows = { [weak self] in self?.anchor.isFollowingBottom ?? false }
        return keeper
    }()
    /// The rows that are not in the lazy stack, and the chat they belong to.
    private var eagerRows = ThreadFeedEagerRows()
    private var eagerChatID: String?
    var pastEnd = false
    var older = GoatBotOlderHistoryTrigger()
    var stabilizeTask: Task<Void, Never>?
    /// The chat whose follow is under way.
    var stabilizingChatID: String?

    /// False once the screen is covered or closed: nothing lays out rows then.
    var isOnScreen = true

    var tailPlacement: ChatFeedTailPlacement { tail.placement(contentFits: contentFits, pastEnd: pastEnd) }

    /// A finger, a bounce, a fold and a jump to a found message keep their own offset.
    private var isAtRest: Bool {
        isOnScreen && !anchor.userScrolling && !anchor.isAnimatedScroll && !anchor.isDisclosureSettling && !anchor.isProgrammaticJumpSettling
    }

    /// The reader sees empty space where the newest row should be.
    var isStranded: Bool {
        isAtRest && tailPlacement.isStranded(following: anchor.isFollowingBottom, pastEnd: pastEnd)
    }

    /// The chat follows its newest row, but a scroll to it ended too early.
    var isShortOfEnd: Bool { isAtRest && anchor.isFollowingBottom && tailPlacement == .belowViewport }

    /// Whether the chat may be moved to its end now.
    var mayMoveToEnd: Bool { (isAtRest && anchor.isFollowingBottom) || isStranded }

    /// The rows in the lazy stack and the ones below it (`ThreadFeedEagerRows`): the reply being written is never in the stack.
    func split(_ items: [GoatBotChatListItem], chatID: String) -> (lazy: ArraySlice<GoatBotChatListItem>, eager: ArraySlice<GoatBotChatListItem>) {
        // The New divider has the same ID in every chat.
        if eagerChatID != chatID { (eagerChatID, eagerRows) = (chatID, ThreadFeedEagerRows()) }
        let start = eagerRows.start(in: items, isReply: \.isStreamingReply) { [self] rowID in
            isAtRest && anchor.isFollowingBottom && places.isFarAbove(rowID)
        }
        return (items[..<start], items[start...])
    }

    func cancelPendingScroll() {
        lastScrollWorkItem?.cancel()
        lastScrollWorkItem = nil
    }

    func cancelDisclosureSettle() {
        disclosureSettleTask?.cancel()
        disclosureSettleTask = nil
    }
}

extension GoatBotChatListItem {
    var isStreamingReply: Bool {
        if case .row(let row, _) = self { return row.isStreaming }
        return false
    }
}
