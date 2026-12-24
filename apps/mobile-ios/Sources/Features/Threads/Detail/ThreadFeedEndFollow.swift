import Foundation

/// Where the feed stands relative to its newest row (RN `ThreadFeed.tsx`): a thread opens at the end
/// (`initialScrollAtEnd`, `:855-856`), lands again when its list first fills (the list key is the thread plus
/// "empty"/"filled", `:381`), and follows the end through any growth while it settles and afterwards
/// (`maintainScrollAtEnd` on data, item and layout changes, `:808-825`), which covers a client that sends the messages first
/// and the work log after. Only the user's own scroll away from the end, a find reveal or an opened fold stop following;
/// coming back to the end resumes it. The Latest button shows only while the feed neither follows nor sits at the end.
struct ThreadFeedEndFollow: Equatable {
    private(set) var landingKey: String?
    /// Thread ID that has already completed a filled landing, so transient empty->filled refreshes
    /// on the same thread never re-trigger `isSettling = true` (`.opacity(0)` solid white flash).
    private(set) var landedFilledThreadID: String?
    /// Landing in progress: the feed stays hidden until its rows hold still (RN `settling`, `:407,767`).
    private(set) var isSettling = false
    private(set) var isFollowing = true
    /// A find reveal holds the feed on its match: being near the bottom does not resume following until the user scrolls
    /// or jumps to the end.
    private(set) var isHoldingReveal = false
    /// The reader scrolled away from the end. Only their own return, Latest or a send takes them back, and never a feed that
    /// merely came to measure as near its end.
    private(set) var readerLeft = false

    static func landingKey(threadID: String, hasRows: Bool) -> String {
        "\(threadID):\(hasRows ? "filled" : "empty")"
    }

    private static func threadID(fromLandingKey key: String) -> String {
        if key.hasSuffix(":filled") { return String(key.dropLast(":filled".count)) }
        if key.hasSuffix(":empty") { return String(key.dropLast(":empty".count)) }
        return key
    }

    /// The list opened or filled. Returns true when the feed must land at its end.
    mutating func begin(key: String) -> Bool {
        guard key != landingKey else { return false }
        let threadID = Self.threadID(fromLandingKey: key)
        if threadID == landedFilledThreadID {
            landingKey = key
            isSettling = false
            isFollowing = true
            isHoldingReveal = false
            readerLeft = false
            return false
        }
        landingKey = key
        if key.hasSuffix(":filled") {
            landedFilledThreadID = threadID
        } else {
            landedFilledThreadID = nil
        }
        isSettling = true
        isFollowing = true
        isHoldingReveal = false
        readerLeft = false
        return true
    }

    /// After the content or viewport changed: scroll to the end only when following and not already there (so a streamed
    /// token at the end costs no scroll), and never while a fold opens or closes.
    func shouldScrollToEnd(nearBottom: Bool, disclosing: Bool) -> Bool {
        isFollowing && !disclosing && !nearBottom
    }

    /// Coalesced bottom-follow decision for content/viewport growth without `.defaultScrollAnchor(..., for: .sizeChanges)`:
    /// stays pinned whenever the feed is following, not disclosing, overflows the viewport, and moved past flush bottom.
    func shouldFollowContentGrowth(atBottom: Bool, contentFits: Bool, disclosing: Bool) -> Bool {
        isFollowing && !disclosing && !contentFits && !atBottom
    }

    /// Maximum wall-clock duration landing may stay in the settling state even under continuous streaming churn.
    static let maxLandingSettleDuration: TimeInterval = 0.5

    /// The rows held still after landing.
    mutating func settled() { isSettling = false }

    /// Guarantees landing settles synchronously once `maxLandingSettleDuration` has elapsed so
    /// continuous streaming geometry updates can never starve/cancel landing settlement.
    @discardableResult
    mutating func settleIfExpired(elapsed: TimeInterval) -> Bool {
        guard isSettling, elapsed >= Self.maxLandingSettleDuration else { return false }
        isSettling = false
        return true
    }

    /// The user touched the feed: landing ends where they are.
    mutating func userScrollBegan() {
        isSettling = false
        isHoldingReveal = false
    }

    /// Being at the end means following it; leaving it by the user's own scroll stops following. Growth alone never does.
    mutating func geometryChanged(nearBottom: Bool, userScrolling: Bool) {
        if nearBottom, !isHoldingReveal {
            guard userScrolling || !readerLeft else { return }
            isFollowing = true
            readerLeft = false
        } else if userScrolling {
            isFollowing = false
            readerLeft = true
        }
    }

    /// A fold opened or closed: the toggled row stays in place (`useThreadFeedDisclosureMotion.ts:96-141`).
    mutating func disclosed() { isFollowing = false }

    /// Find in thread moved to a match.
    mutating func revealed() {
        isSettling = false
        isFollowing = false
        isHoldingReveal = true
    }

    /// Latest, or the composer's send, went to the end.
    mutating func jumpedToEnd() {
        readerLeft = false
        isFollowing = true
        isHoldingReveal = false
    }

    /// The feed's scroll target changed outside a user scroll. `jumped` means the screen also marked a jump to the newest
    /// row (Latest, a send, the load): follow the end (returns true: scroll there). Otherwise a row before the last few is a
    /// find match: stop following (RN suspends following for a find jump, `ThreadFeed.tsx:430-433`). A row among the last few
    /// is the scroll view reporting its own position while rows append, which changes nothing.
    /// While the content fits there is nothing to reveal: the scroll view's own report of any row changes nothing.
    mutating func screenMoved(to rowID: String, jumped: Bool, tailRowIDs: [String], contentFits: Bool = false) -> Bool {
        if jumped {
            jumpedToEnd()
            return true
        }
        if !isSettling, !contentFits, !tailRowIDs.contains(rowID) { revealed() }
        return false
    }

    /// What the Latest button reads: pinned while following or sitting at the end.
    func isPinned(nearBottom: Bool) -> Bool { isFollowing || nearBottom }
}
