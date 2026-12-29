import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The feed's rows in a form that is cheap to compare. A change can leave no row on screen without any scroll or resize.
struct ThreadFeedRowsRevision: Equatable {
    let count: Int
    let first: String?
    let last: String?

    init(_ rows: [ThreadFeedRow]) {
        count = rows.count
        first = rows.first?.id
        last = rows.last?.id
    }
}

/// The way out of a viewport that shows no row although the feed has some: the lazy stack laid none out at this offset. A finger
/// brings them back by moving the offset, so this does the same. Quick at first, then twice a second for as long as it is blank.
struct ChatFeedBlankRescue: Equatable, Sendable {
    enum Move: Equatable, Sendable {
        case wait
        /// One point and back.
        case nudge
        /// To a row that many places away, so that the way back lays rows out.
        case away(rows: Int)
        case back
        case finished
    }

    static let quickMoves = 5
    static let quickPauseMs: UInt64 = 32
    static let slowPauseMs: UInt64 = 500
    /// Below this height nothing of a row can be expected: the keyboard and the cards leave no room.
    static let smallestViewport: CGFloat = 44

    private(set) var moves = 0
    private var blankSamples = 0
    private var shownSamples = 0
    private var isAway = false

    var pauseMs: UInt64 { isAway || moves < Self.quickMoves || shownSamples > 0 ? Self.quickPauseMs : Self.slowPauseMs }

    static func isBlank(hasRows: Bool, viewport: CGFloat, showsRow: Bool) -> Bool {
        hasRows && viewport >= smallestViewport && !showsRow
    }

    mutating func next(isBlank: Bool, rowsPerScreen: Int) -> Move {
        if isAway {
            isAway = false
            return .back
        }
        guard isBlank else {
            blankSamples = 0
            shownSamples += 1
            return shownSamples >= 2 ? .finished : .wait
        }
        shownSamples = 0
        blankSamples += 1
        // Rows can arrive a frame after the scroll.
        guard blankSamples > 1 || moves > 0 else { return .wait }
        moves += 1
        guard moves > 1 else { return .nudge }
        isAway = true
        // One screen of rows at most while it may still be quick, or old messages flash by. After that further each time.
        let reach = 2 << (2 * min(moves - 1, 5))
        return .away(rows: moves <= Self.quickMoves ? min(reach, max(1, rowsPerScreen)) : reach)
    }
}

extension ChatFeedBlankRescue {
    /// Returns at once in the foreground. In the background nobody sees the feed and it may lay no rows out, so a rescue would
    /// go on for nothing. It waits there without a timer. Also returns when its task is cancelled.
    @MainActor
    static func waitForForeground(isInBackground: (() -> Bool)? = nil, center: NotificationCenter = .default) async {
        #if canImport(UIKit)
        // It listens before it asks, so a return in between is heard. The app still counts as in the background while it says
        // that it will enter the foreground, so a question right after that needs the second notification.
        let (returns, heard) = AsyncStream.makeStream(of: Void.self)
        let observers = [UIApplication.willEnterForegroundNotification, UIApplication.didBecomeActiveNotification].map {
            center.addObserver(forName: $0, object: nil, queue: nil) { _ in heard.yield() }
        }
        defer { observers.forEach { center.removeObserver($0) } }
        guard isInBackground?() ?? (UIApplication.shared.applicationState == .background) else { return }
        for await _ in returns { return }
        #endif
    }

    /// The row to scroll away to from `goal`: before it, or within a screen after it near the top. Never the end of the feed,
    /// which would count as the reader's wish to follow it.
    static func awayRow(from goal: Int, rowsAway: Int, rowsPerScreen: Int, count: Int) -> Int {
        guard goal < rowsPerScreen else { return max(0, goal - rowsAway) }
        return min(count - 1, goal + min(rowsAway, rowsPerScreen))
    }
}

extension ThreadFeedScrollTracker {
    /// Rows exist, the feed has room for them, and none is on screen.
    var isBlank: Bool {
        guard ThreadFeedRowPlaces.canMeasure, isOnScreen, let lastState else { return false }
        return ChatFeedBlankRescue.isBlank(
            hasRows: hasRows, viewport: min(CGFloat(lastState.roundedViewportHeight), places.viewport ?? .infinity), showsRow: places.current != nil
        )
    }

    /// The rescue scrolls away and back. What shows on its way was not chosen by the reader, unless they touch the feed.
    var mayMoveReadingPlace: Bool { blankRescue == nil || userScrolling }

    /// Remembers what is being read, for the way back out of a blank viewport.
    func noteReadingPlace(in rows: [ThreadFeedRow]) {
        guard mayMoveReadingPlace, let now = places.current else { return }
        remember(now, in: rows, shown: places.shownCount)
    }

    func remember(_ place: ThreadFeedReadingPlace, in rows: [ThreadFeedRow], shown: Int) {
        readingPlace = place
        rowsAtPlace = rows
        rowsPerScreen = max(2, shown)
    }

    /// The row that was being read, or the nearest one before it that is still in the feed.
    func placeToReturn(among ids: [String]) -> ThreadFeedReadingPlace? {
        guard let readingPlace else { return nil }
        let left = Set(ids)
        if left.contains(readingPlace.rowID) { return readingPlace }
        guard let index = rowsAtPlace.firstIndex(where: { $0.id == readingPlace.rowID }) else { return nil }
        let nearest = rowsAtPlace[..<index].last { left.contains($0.id) } ?? rowsAtPlace[index...].first { left.contains($0.id) }
        return nearest.map { ThreadFeedReadingPlace(rowID: $0.id, top: 0, height: 0, viewport: 0) }
    }

    /// One line for each time the feed went blank, with what tells the causes apart.
    func logBlank() {
        GoatCoreLog.warning(
            "Thread feed blank: following=\(endFollow.isFollowing) userScrolling=\(userScrolling) loading=\(olderHistoryRequestInFlight) "
                + "end=\(tailPlacement) \(places.description) content=\(lastState?.roundedContentHeight ?? 0) row=\(readingPlace?.rowID ?? "none")"
        )
    }
}
