import SwiftUI

/// Coarse equatable scroll state observed by `.onScrollGeometryChange`: strips continuous per-frame
/// pixel offsets so steady 120Hz scrolling fires ZERO SwiftUI body updates.
struct ThreadFeedCoarseScrollState: Equatable {
    let nearBottom: Bool
    let atBottom: Bool
    let nearTop: Bool
    let contentFits: Bool
    /// 0 = at top (alpha 0), 1 = within fade band (0..<14pt), 2 = scrolled past fade band (>= 14pt).
    let topFadeBucket: UInt8
    let roundedContentHeight: Int
    let roundedViewportHeight: Int
    /// Empty space below the last row fills the bottom of the viewport.
    let pastEnd: Bool

    init(
        nearBottom: Bool,
        nearTop: Bool,
        contentFits: Bool,
        topFadeBucket: UInt8,
        roundedContentHeight: Int,
        roundedViewportHeight: Int,
        atBottom: Bool = false,
        pastEnd: Bool = false
    ) {
        self.nearBottom = nearBottom
        self.atBottom = atBottom
        self.nearTop = nearTop
        self.contentFits = contentFits
        self.topFadeBucket = topFadeBucket
        self.roundedContentHeight = roundedContentHeight
        self.roundedViewportHeight = roundedViewportHeight
        self.pastEnd = pastEnd
    }

    static func from(_ metrics: ThreadFeedScrollMetrics) -> Self {
        let bucket: UInt8
        if metrics.topScrolledOffset <= 0.5 {
            bucket = 0
        } else if metrics.topScrolledOffset < ThreadFeedTopEdgeFadeOverlay.fadeHeight {
            bucket = 1
        } else {
            bucket = 2
        }
        return Self(
            nearBottom: metrics.nearBottom,
            nearTop: metrics.nearTop,
            contentFits: metrics.contentFits,
            topFadeBucket: bucket,
            roundedContentHeight: Int(saturating: metrics.contentHeight.rounded()),
            roundedViewportHeight: Int(saturating: metrics.viewportHeight.rounded()),
            atBottom: metrics.atBottom,
            pastEnd: metrics.pastEnd
        )
    }

    static func fadeOffset(forBucket bucket: UInt8) -> CGFloat {
        switch bucket {
        case 0: return 0
        case 1: return ThreadFeedTopEdgeFadeOverlay.fadeHeight * 0.5
        default: return ThreadFeedTopEdgeFadeOverlay.fadeHeight
        }
    }
}

/// Non-observable scroll/pagination controller owned by `ThreadFeedScrollView` so 120Hz scroll bookkeeping
/// and single-flight/cooldown pagination guards never trigger SwiftUI body invalidations.
@MainActor
final class ThreadFeedScrollTracker {
    static let olderHistoryCooldownSeconds: TimeInterval = 0.35
    static let bottomFollowCoalesceIntervalMs: UInt64 = 32

    /// Landing & end-follow state lives off SwiftUI `@State` so steady 120Hz `roundedContentHeight`
    /// geometry updates never invalidate `ThreadFeedScrollView.body`.
    var endFollow = ThreadFeedEndFollow()
    var lastState: ThreadFeedCoarseScrollState?
    var userScrolling = false
    var handledJumps = 0
    var handledFindReveals = 0
    var landingStartedAt: Date?
    var landingTask: Task<Void, Never>?
    var landingDeadlineTask: Task<Void, Never>?
    var settleTask: Task<Void, Never>?
    var bottomFollowTask: Task<Void, Never>?
    var olderHistoryRecheck: Task<Void, Never>?
    /// Where the feed's last row really is.
    let tail = ChatFeedTail()
    /// Where the rows on screen are.
    let places = ThreadFeedRowPlaces()
    /// Moves the feed, and tells which rows are laid out.
    let keeper = ThreadFeedOffsetKeeper()
    let rowActions = ThreadFeedRowActionsStore()
    /// Used by the split of Build 29 only, which this feed no longer asks for.
    var eagerRows = ThreadFeedEagerRows()
    /// A fold opens or closes, or older rows take their place: at most about 400 ms. Never a wait for the network.
    var foldSettling = false
    var hasRows = false
    var rowsRecheck: Task<Void, Never>?
    var blankRescue: Task<Void, Never>?
    /// Which rescue `blankRescue` is, so that one that was cancelled does not clear a later one.
    var blankRescueNumber = 0
    /// The row that was being read when rows were last on screen, and the feed's rows of that moment.
    var readingPlace: ThreadFeedReadingPlace?
    var rowsAtPlace: [ThreadFeedRow] = []
    var rowsPerScreen = 8
    /// False once the screen is covered or closed: nothing lays out rows then.
    var isOnScreen = true
    private var bottomFollowToken: UInt64 = 0
    private(set) var olderHistoryRequestInFlight = false
    private(set) var lastOlderHistoryCompletedAt: Date?

    var hasPendingBottomFollow: Bool {
        bottomFollowTask != nil
    }

    func nextBottomFollowToken() -> UInt64 {
        bottomFollowToken &+= 1
        return bottomFollowToken
    }

    func clearBottomFollowTaskIfMatching(_ token: UInt64) {
        if bottomFollowToken == token {
            bottomFollowTask = nil
        }
    }

    /// Passive growth respects disclosure settling and active user scrolling; explicit jumps (Latest/Send/Landing)
    /// execute even during scroll deceleration or right after a disclosure, yielding only to a fresh finger touch
    /// (`phase == .interacting` cancels `bottomFollowTask`) or loss of `endFollow.isFollowing`.
    func shouldExecuteBottomFollow(explicitJump: Bool, disclosing: Bool) -> Bool {
        guard endFollow.isFollowing else { return false }
        if explicitJump { return true }
        return !disclosing && !userScrolling
    }

    func cancelPendingBottomFollow() {
        bottomFollowTask?.cancel()
        bottomFollowTask = nil
    }

    func cancelLandingTasks() {
        landingTask?.cancel()
        landingTask = nil
        landingDeadlineTask?.cancel()
        landingDeadlineTask = nil
    }

    /// Another screen covers the feed or takes its place. A scroll under way then ends without a word, and so does a fold.
    func leftScreen() {
        isOnScreen = false
        userScrolling = false
        foldSettling = false
        keeper.onRows = nil
        keeper.rest()
        cancelAllTasks()
    }

    func cancelAllTasks() {
        cancelLandingTasks()
        rowsRecheck?.cancel()
        rowsRecheck = nil
        blankRescue?.cancel()
        blankRescue = nil
        settleTask?.cancel()
        settleTask = nil
        bottomFollowTask?.cancel()
        bottomFollowTask = nil
        olderHistoryRecheck?.cancel()
        olderHistoryRecheck = nil
    }

    /// Applies a scroll geometry update off SwiftUI `@State` and returns `true` only when
    /// `endFollow.isSettling` transitioned (the sole property mirrored into view `@State`).
    @discardableResult
    func handleGeometryChange(_ new: ThreadFeedCoarseScrollState) -> Bool {
        let wasSettling = endFollow.isSettling
        lastState = new
        noteReader()
        return endFollow.isSettling != wasSettling
    }

    /// The reader's own scroll follows the end only once it is there, and leaves it with the first few points.
    func noteReader() {
        guard mayMoveReadingPlace, let lastState else { return }
        let atEnd = userScrolling ? lastState.atBottom || lastState.pastEnd : lastState.nearBottom
        // A reply that grows under the finger, or during a fling that has arrived, moves the end away. The reader did not leave it.
        if userScrolling, !atEnd, endFollow.isFollowing, keeper.isAttached, !keeper.readerWentUp { return }
        endFollow.geometryChanged(nearBottom: atEnd || lastState.contentFits, userScrolling: userScrolling)
    }

    /// Whether new rows and a new screen size leave the feed at its end.
    var staysAtEnd: Bool { endFollow.isFollowing && !userScrolling && !foldSettling && blankRescue == nil }

    /// The rescue is over. Where it left the feed counts again, also when nothing moves any more.
    func rescueEnded() {
        blankRescue = nil
        if let lastState { handleGeometryChange(lastState) }
    }

    func consumeFindReveal(_ currentReveals: Int) -> Bool {
        guard currentReveals != handledFindReveals else { return false }
        handledFindReveals = currentReveals
        return true
    }

    func canStartOlderHistoryLoad(now: Date) -> Bool {
        guard !olderHistoryRequestInFlight else { return false }
        if let completedAt = lastOlderHistoryCompletedAt,
           now.timeIntervalSince(completedAt) < Self.olderHistoryCooldownSeconds
        {
            return false
        }
        return true
    }

    var isAtTop: Bool { lastState.map { $0.nearTop || $0.contentFits } ?? true }

    /// The reader is at the top and wants to go on: scrolled there, or touches the feed there. A feed that hardly scrolls counts
    /// as being at its end all the time, so there only the touch says it.
    func wantsOlderHistory(isDrag: Bool, isLoading: Bool, now: Date) -> Bool {
        guard lastState != nil, isAtTop, !isLoading, !endFollow.isSettling, canStartOlderHistoryLoad(now: now) else { return false }
        return isDrag || (lastState?.contentFits == false && !endFollow.isFollowing)
    }

    /// Takes the only slot for a load. `isLoading` is a load started elsewhere (find, a branch, a search hit): it refuses before
    /// the slot is taken, because nobody would give the slot back.
    @discardableResult
    func beginOlderHistoryLoad(isLoading: Bool = false) -> Bool {
        guard !olderHistoryRequestInFlight, !isLoading else { return false }
        olderHistoryRequestInFlight = true
        return true
    }

    func finishOlderHistoryLoad(now: Date) {
        olderHistoryRequestInFlight = false
        lastOlderHistoryCompletedAt = now
    }
}

/// What the feed reads from its scroll geometry: whether the newest row is in view, whether the reader reached the
/// top edge for older-history pagination, and the content and viewport heights whose changes mean rows arrived, grew
/// or the keyboard moved.
struct ThreadFeedScrollMetrics: Equatable {
    let nearBottom: Bool
    let atBottom: Bool
    let nearTop: Bool
    /// How many points the scroll view has scrolled past its resting top edge (drives the subtle top-edge fade).
    let topScrolledOffset: CGFloat
    /// The whole content shows between the insets: there is nothing below to go to.
    let contentFits: Bool
    let contentHeight: CGFloat
    let viewportHeight: CGFloat
    /// The offset lies past the end of the content: only empty space shows below the last row.
    let pastEnd: Bool

    /// The distance from the end counts the bottom inset the feed scrolls under (the floating control band); within 48 pt is
    /// at the end. Within 80 pt of the top edge triggers scroll-up history pagination.
    static func measure(offsetY: CGFloat, containerHeight: CGFloat, contentHeight: CGFloat, insetTop: CGFloat, insetBottom: CGFloat) -> Self {
        let distanceFromBottom = contentHeight + insetBottom - (offsetY + containerHeight)
        let topOffset = max(0, offsetY + insetTop)
        let pastEnd = ChatFeedEnd.isPastEnd(
            offsetY: offsetY, contentHeight: contentHeight, containerHeight: containerHeight,
            insetTop: insetTop, insetBottom: insetBottom
        )
        return ThreadFeedScrollMetrics(
            nearBottom: distanceFromBottom <= 48,
            atBottom: distanceFromBottom <= 4 && !pastEnd,
            nearTop: topOffset <= 80,
            topScrolledOffset: topOffset,
            contentFits: containerHeight > 0 && contentHeight + insetTop + insetBottom <= containerHeight + 0.5,
            contentHeight: contentHeight,
            viewportHeight: containerHeight,
            pastEnd: pastEnd
        )
    }
}
