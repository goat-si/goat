import CoreGraphics
import Foundation

/// Process-scoped read watermark fallback for chats on hosts that do not track `lastVisitedAt`
/// (1:1 port of RN `localReads` in `useGoatBotVisitSnapshot.ts:4-25`).
public final class GoatBotLocalReadStore: @unchecked Sendable {
    public static let shared = GoatBotLocalReadStore()

    private let lock = NSLock()
    private var readsByConversation: [String: Date] = [:]

    public init() {}

    public func lastRead(for conversationKey: String) -> Date? {
        lock.withLock { readsByConversation[conversationKey] }
    }

    public func recordRead(for conversationKey: String, at date: Date) {
        lock.withLock {
            if let existing = readsByConversation[conversationKey],
               existing.timeIntervalSinceReferenceDate >= date.timeIntervalSinceReferenceDate {
                return
            }
            readsByConversation[conversationKey] = date
        }
    }

    public func reset() {
        lock.withLock { readsByConversation.removeAll() }
    }
}

/// One interval during a focused visit while the person could not see the chat (e.g. iOS `.inactive`).
/// Port of RN `GoatBotAwayInterval` (`useGoatBotVisitSnapshot.ts:42-45`).
public struct GoatBotAwayInterval: Sendable, Equatable, Hashable {
    public var after: Date?
    public var upTo: Date?

    public init(after: Date?, upTo: Date?) {
        self.after = after
        self.upTo = upTo
    }
}

/// Read boundary captured once per focused visit BEFORE recording `visit` mark-read, so persisting
/// mark-read never erases or moves the `"New"` divider during the current visit.
/// Port of RN `GoatBotVisitSnapshot` (`useGoatBotVisitSnapshot.ts:27-40`).
public struct GoatBotVisitSnapshot: Sendable, Equatable, Hashable {
    public let key: String
    public let readUpTo: Date?
    public let newestAtOpen: Date?
    public var away: [GoatBotAwayInterval]

    public init(
        key: String,
        readUpTo: Date?,
        newestAtOpen: Date?,
        away: [GoatBotAwayInterval] = []
    ) {
        self.key = key
        self.readUpTo = readUpTo
        self.newestAtOpen = newestAtOpen
        self.away = away
    }
}

/// The first unread bot row (where the `"New"` divider sits) and all unread bot row IDs in this visit.
/// Port of RN `goatBotUnreadMark` (`goatBotUnread.ts:21-56`).
public struct GoatBotUnreadMark: Sendable, Equatable, Hashable {
    public let firstID: String
    public let count: Int
    public let ids: [String]

    public init(firstID: String, count: Int, ids: [String]) {
        self.firstID = firstID
        self.count = count
        self.ids = ids
    }
}

/// Pure calculation matching RN `goatBotUnreadMark` (`apps/mobile/src/features/goat-bot/goatBotUnread.ts:21-56`):
/// marks bot replies spoken strictly after `readUpTo` and up to `newestAtOpen`, plus any bot replies
/// that arrived during `away` intervals, preserving `kept` IDs marked earlier in the same visit.
public func goatBotUnreadMark(
    rows: [GoatBotChatRow],
    readUpTo: Date?,
    newestAtOpen: Date?,
    kept: Set<String> = [],
    away: [GoatBotAwayInterval] = []
) -> GoatBotUnreadMark? {
    struct Span {
        let after: TimeInterval
        let upTo: TimeInterval
    }

    var intervals: [Span] = []
    if let readUpTo, let newestAtOpen {
        intervals.append(Span(
            after: readUpTo.timeIntervalSinceReferenceDate,
            upTo: newestAtOpen.timeIntervalSinceReferenceDate
        ))
    }
    for interval in away {
        guard let upTo = interval.upTo else { continue }
        let after = interval.after?.timeIntervalSinceReferenceDate ?? -.infinity
        intervals.append(Span(after: after, upTo: upTo.timeIntervalSinceReferenceDate))
    }

    var ids: [String] = []
    for row in rows {
        if !kept.contains(row.id) {
            guard row.countsAsUnread else { continue }
            let spoke = row.createdAt.timeIntervalSinceReferenceDate
            guard intervals.contains(where: { spoke > $0.after && spoke <= $0.upTo }) else {
                continue
            }
        }
        ids.append(row.id)
    }
    guard let firstID = ids.first else { return nil }
    return GoatBotUnreadMark(firstID: firstID, count: ids.count, ids: ids)
}

/// Stateful unread-divider + top-pill tracker matching RN `useGoatBotVisitSnapshot` + `useGoatBotUnread`
/// (`GoatBotUnreadMarker.tsx:34-118`, `useGoatBotVisitSnapshot.ts:51-120`).
public struct GoatBotUnreadTracker: Sendable, Equatable {
    private var focusCounter: Int = 0
    private var isFocused: Bool = false
    private var isReading: Bool = true
    private var isPaused: Bool = false
    private var seenNewestAt: Date?
    private var clearedVisitKey: String?
    private var clearedAwayCount: Int = 0
    private var settledVisitKey: String?
    private var settledFirstID: String?
    private var keptVisitKey: String?
    private var keptIDs: Set<String> = []
    private var dividerAboveViewport: Bool = false
    private var dividerVisible: Bool = false

    public private(set) var visitSnapshot: GoatBotVisitSnapshot?
    public private(set) var currentMark: GoatBotUnreadMark?

    public init() {}

    /// Row ID before which the `"New"` divider should be inserted, if any.
    public var dividerRowID: String? { currentMark?.firstID }

    /// Number of unread messages marked by the current `"New"` divider.
    public var unreadCount: Int { currentMark?.count ?? 0 }

    /// Count shown in the top floating `"N new messages"` pill when the divider sits above the viewport
    /// and has not yet been seen or dismissed in this visit.
    public var topPillCount: Int? {
        guard let mark = currentMark,
              let visitKey = visitSnapshot?.key,
              dividerAboveViewport,
              !(settledVisitKey == visitKey && settledFirstID == mark.firstID) else {
            return nil
        }
        return mark.count
    }

    /// Starts or refreshes a focused visit. Captures `readUpTo` and `newestAtOpen` once per visit key
    /// once the chat has loaded (`loaded == true`), so later `visit` mark-read calls cannot erase the divider.
    public mutating func syncVisit(
        focused: Bool,
        reading: Bool,
        conversationKey: String?,
        loaded: Bool,
        lastVisitedAt: Date?,
        newestAt: Date?,
        rows: [GoatBotChatRow]
    ) {
        if focused != isFocused {
            isFocused = focused
            if focused {
                focusCounter += 1
            } else {
                visitSnapshot = nil
                currentMark = nil
                isPaused = false
                seenNewestAt = nil
                dividerAboveViewport = false
                dividerVisible = false
                return
            }
        }
        isReading = reading
        guard isFocused, let conversationKey else {
            visitSnapshot = nil
            currentMark = nil
            return
        }
        let key = "\(conversationKey):\(focusCounter)"
        if visitSnapshot?.key != key {
            guard loaded else {
                currentMark = nil
                return
            }
            visitSnapshot = GoatBotVisitSnapshot(
                key: key,
                readUpTo: lastVisitedAt,
                newestAtOpen: newestAt,
                away: []
            )
            isPaused = !reading
            seenNewestAt = newestAt
            dividerAboveViewport = false
            dividerVisible = false
            if !reading {
                visitSnapshot?.away.append(GoatBotAwayInterval(after: newestAt, upTo: newestAt))
            }
        } else if var snap = visitSnapshot {
            if !reading && !isPaused {
                isPaused = true
                snap.away.append(GoatBotAwayInterval(after: seenNewestAt, upTo: newestAt))
            } else if !reading, !snap.away.isEmpty {
                let lastIdx = snap.away.count - 1
                if snap.away[lastIdx].upTo != newestAt {
                    snap.away[lastIdx].upTo = newestAt
                }
            } else if reading && isPaused {
                if !snap.away.isEmpty {
                    let lastIdx = snap.away.count - 1
                    if snap.away[lastIdx].upTo != newestAt {
                        snap.away[lastIdx].upTo = newestAt
                    }
                }
                isPaused = false
                seenNewestAt = newestAt
            } else if reading, seenNewestAt != newestAt {
                isPaused = false
                seenNewestAt = newestAt
            }
            visitSnapshot = snap
        }
        recomputeMark(rows: rows)
    }

    public mutating func recomputeMark(rows: [GoatBotChatRow]) {
        guard let snap = visitSnapshot else {
            currentMark = nil
            return
        }
        let activeKept = keptVisitKey == snap.key ? keptIDs : []
        let isCleared = clearedVisitKey == snap.key
        let effectiveAway: [GoatBotAwayInterval]
        if isCleared {
            let start = min(clearedAwayCount, snap.away.count)
            effectiveAway = Array(snap.away[start...])
        } else {
            effectiveAway = snap.away
        }
        let mark: GoatBotUnreadMark?
        if isCleared {
            mark = goatBotUnreadMark(rows: rows, readUpTo: nil, newestAtOpen: nil, kept: activeKept, away: effectiveAway)
        } else {
            mark = goatBotUnreadMark(
                rows: rows,
                readUpTo: snap.readUpTo,
                newestAtOpen: snap.newestAtOpen,
                kept: activeKept,
                away: effectiveAway
            )
        }
        if let mark {
            var merged = activeKept
            var changed = false
            for id in mark.ids where merged.insert(id).inserted { changed = true }
            if changed || keptVisitKey != snap.key {
                keptVisitKey = snap.key
                keptIDs = merged
            }
        }
        currentMark = mark
        if mark == nil {
            dividerAboveViewport = false
            dividerVisible = false
        }
    }

    public mutating func markDividerVisible() {
        dividerVisible = true
        dividerAboveViewport = false
        settleCurrent()
    }

    public mutating func markDividerHidden(isAtBottom: Bool) {
        dividerVisible = false
        if currentMark != nil && isAtBottom {
            dividerAboveViewport = true
        }
    }

    public mutating func setDividerAboveViewport(_ above: Bool) {
        guard currentMark != nil else {
            dividerAboveViewport = false
            return
        }
        if !above && dividerVisible {
            dividerAboveViewport = false
            return
        }
        dividerAboveViewport = above
    }

    /// Evaluates real scroll viewport geometry (`P0-3` fix):
    /// - Materialized divider intersecting `[0, viewportHeight]` -> marks visible & settles the pill.
    /// - Materialized divider with `frame.maxY <= 0` -> marks above viewport (top pill shows unless settled).
    /// - Unmaterialized divider (`frame == nil`) while anchored at bottom and content overflows viewport ->
    ///   divider sits in lazy `older` rows above viewport, so top pill shows immediately on open!
    public mutating func applyViewportEvaluation(
        dividerFrame: CGRect?,
        viewportHeight: CGFloat,
        isAtBottom: Bool,
        contentFits: Bool
    ) {
        let state = GoatBotUnreadViewportState.evaluate(
            dividerFrame: dividerFrame,
            viewportHeight: viewportHeight,
            hasDivider: currentMark != nil,
            isAtBottom: isAtBottom,
            contentFits: contentFits
        )
        if state.visible {
            markDividerVisible()
        } else {
            dividerVisible = false
            dividerAboveViewport = state.aboveViewport
        }
    }

    public mutating func jumpToDivider() {
        settleCurrent()
        dividerAboveViewport = false
    }

    public mutating func dismissPill() {
        settleCurrent()
        dividerAboveViewport = false
    }

    /// Sending a user message catches up with everything marked so far in this visit (RN `unread.clear`).
    public mutating func clearOnSend(rows: [GoatBotChatRow]) {
        guard let snap = visitSnapshot else { return }
        clearedVisitKey = snap.key
        clearedAwayCount = snap.away.count
        keptVisitKey = snap.key
        keptIDs = []
        dividerAboveViewport = false
        recomputeMark(rows: rows)
    }

    public mutating func resetForChatSwitch() {
        visitSnapshot = nil
        currentMark = nil
        isPaused = false
        seenNewestAt = nil
        clearedVisitKey = nil
        clearedAwayCount = 0
        settledVisitKey = nil
        settledFirstID = nil
        keptVisitKey = nil
        keptIDs = []
        dividerAboveViewport = false
        dividerVisible = false
        if isFocused {
            focusCounter += 1
        }
    }

    private mutating func settleCurrent() {
        guard let visitKey = visitSnapshot?.key, let firstID = currentMark?.firstID else { return }
        settledVisitKey = visitKey
        settledFirstID = firstID
    }
}

/// Pure scroll-viewport visibility evaluation for the `"New"` unread divider (`P0-3`).
public enum GoatBotUnreadViewportState {
    public struct Result: Sendable, Equatable {
        public let visible: Bool
        public let aboveViewport: Bool
    }

    public static func evaluate(
        dividerFrame: CGRect?,
        viewportHeight: CGFloat,
        hasDivider: Bool,
        isAtBottom: Bool,
        contentFits: Bool
    ) -> Result {
        guard hasDivider else {
            return Result(visible: false, aboveViewport: false)
        }
        guard viewportHeight.isFinite, viewportHeight > 0 else {
            return Result(visible: false, aboveViewport: false)
        }
        if let frame = dividerFrame, frame.minY.isFinite, frame.maxY.isFinite {
            if frame.maxY <= 0 {
                return Result(visible: false, aboveViewport: true)
            }
            if frame.minY < viewportHeight && frame.maxY > 0 {
                return Result(visible: true, aboveViewport: false)
            }
            return Result(visible: false, aboveViewport: false)
        }
        // Unmaterialized in lazy `older` rows while content overflows viewport (stays true even after
        // scrolling slightly up off the bottom until the divider actually materializes in view, R2 P2-1).
        if !contentFits {
            return Result(visible: false, aboveViewport: true)
        }
        return Result(visible: false, aboveViewport: false)
    }
}

/// Tracks bot replies arriving below while the person is scrolled up reading earlier messages.
/// 1:1 port of RN `useGoatBotNewBelow.ts:15-86`.
public struct GoatBotNewBelowTracker: Sendable, Equatable {
    public private(set) var scope: String
    public private(set) var known: [String]
    public private(set) var unread: [String]
    public private(set) var atEnd: Bool

    public init(scope: String = "", rows: [GoatBotChatRow] = []) {
        self.scope = scope
        self.known = Self.botRowIDs(rows)
        self.unread = []
        self.atEnd = true
    }

    public var count: Int { atEnd ? 0 : unread.count }

    public static func botRowIDs(_ rows: [GoatBotChatRow]) -> [String] {
        rows.compactMap { $0.countsAsUnread ? $0.id : nil }
    }

    /// Updates tracked messages for `scope`. Disjoint older-history pages never count;
    /// streaming updates to an already-known row ID count at most once.
    public mutating func sync(rows: [GoatBotChatRow], scope nextScope: String) {
        let ids = Self.botRowIDs(rows)
        if scope != nextScope {
            scope = nextScope
            known = ids
            unread = []
            atEnd = true
            return
        }
        let knownSet = Set(known)
        var lastKnown = -1
        for (index, id) in ids.enumerated() where knownSet.contains(id) {
            lastKnown = index
        }
        let added = ids.filter { !knownSet.contains($0) }
        guard !added.isEmpty else { return }
        let disjoint = lastKnown < 0 && !known.isEmpty
        let fresh: [String]
        if disjoint {
            fresh = []
        } else {
            let start = lastKnown + 1
            fresh = start < ids.count ? ids[start...].filter { !knownSet.contains($0) } : []
        }
        known.append(contentsOf: added)
        if !atEnd && !fresh.isEmpty {
            unread.append(contentsOf: fresh)
        }
    }

    public mutating func setAtEnd(_ nextAtEnd: Bool) {
        guard nextAtEnd != atEnd else { return }
        atEnd = nextAtEnd
        if nextAtEnd {
            unread = []
        }
    }

    public mutating func caughtUp() {
        if !unread.isEmpty { unread = [] }
    }
}
