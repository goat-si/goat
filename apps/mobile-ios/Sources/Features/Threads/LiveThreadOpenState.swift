import Foundation
import ObjectiveC

/// A position in one thread's log, as `thread_caught_up` reports it.
struct ThreadFeedCursor: Equatable, Sendable {
    let epoch: String
    let seq: UInt64

    init(epoch: String, seq: UInt64) {
        self.epoch = epoch
        self.seq = seq
    }

    init?(caughtUpFrame rawJSON: String) {
        guard let cursor = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)?["cursor"] as? [String: Any],
              let epoch = (cursor["epoch"] as? String)?.feedTrimmedNonEmpty,
              let seq = LiveGoatCoreClientProjections.uint64Value(cursor["seq"]) else { return nil }
        self.init(epoch: epoch, seq: seq)
    }

    var json: String { LiveGoatCoreClientProjections.encodeJSON(["epoch": epoch, "seq": seq]) }
}

/// What a client remembers about opening threads: when each page was saved, which subscriptions still replay, and which
/// screens wait for their first page.
///
/// Lock order: `subscriptionOrder` -> `LiveGoatCoreClient.lock`. The inner lock here calls nothing while it is held.
final class LiveThreadOpenState: @unchecked Sendable {
    struct Timing: Sendable {
        /// A first page may take this long on a link that went quiet.
        var pageTimeout: Duration = .seconds(30)
        /// And this long while the socket still delivers frames.
        var activePageTimeout: Duration = .seconds(60)
        /// Without a page after this long the live stream starts anyway.
        var subscribeWait: Duration = .seconds(2)
        /// A socket counts as delivering when it was heard from this recently.
        var activityWindow: Duration = .seconds(5)
        var poll: Duration = .milliseconds(250)
        /// A replay without `thread_caught_up` is over once the socket was silent this long, or after `replayLimit`.
        var replaySilence: Duration = .milliseconds(1_500)
        var replayLimit: Duration = .seconds(20)
        /// The models of another machine may delay its first page this long; they arrive as an update afterwards.
        var providerWait: Duration = .seconds(2)
        /// New messages wait this long for the lines between them and the older ones. After that they show with a mark in between.
        var gapWait: Duration = .seconds(2)
        /// An unchanged page is written again after this long, so its age stays right after a restart.
        var savedAtRefresh: TimeInterval = 300
    }

    private static let maxRemembered = 128

    let subscriptionOrder = NSRecursiveLock()
    private let lock = NSLock()
    private var storedTiming = Timing()
    private var savedAt: [String: Date] = [:]
    private var persistedAt: [String: Date] = [:]
    private var replySizes: [String: Int] = [:]
    private var replaying: Set<String> = []
    /// The reads that close a hole in a thread, by socket and thread.
    private var gapReads: [String: Task<Bool, Never>] = [:]
    /// Loads that still wait for their first page, and the threads somebody wanted to subscribe meanwhile.
    private var holds: [String: Int] = [:]
    private var deferred: Set<String> = []
    private var followsFrames = false
    /// The last line each thread feed delivered, so a renewed feed sends only what came after it.
    private var cursors: [String: ThreadFeedCursor] = [:]
    /// The parameters each open feed was opened with. The Rust client names a feed by this exact text.
    private var sentParams: [String: String] = [:]

    var timing: Timing {
        get { lock.withLock { storedTiming } }
        set { lock.withLock { storedTiming = newValue } }
    }

    func claimFrameFollow() -> Bool { lock.withLock { defer { followsFrames = true }; return !followsFrames } }

    // MARK: Saved pages

    func savedAt(_ scoped: String) -> Date? { lock.withLock { savedAt[scoped] } }

    func noteSaved(_ scoped: String, at date: Date?) {
        lock.withLock {
            if savedAt.count >= Self.maxRemembered, savedAt[scoped] == nil { savedAt.removeAll() }
            savedAt[scoped] = date
        }
    }

    func persistedPageIsOld(_ scoped: String, now: Date) -> Bool {
        lock.withLock { persistedAt[scoped].map { now.timeIntervalSince($0) > storedTiming.savedAtRefresh } ?? false }
    }

    func notePersisted(_ scoped: String, at date: Date) {
        lock.withLock {
            if persistedAt.count >= Self.maxRemembered, persistedAt[scoped] == nil { persistedAt.removeAll() }
            persistedAt[scoped] = date
        }
    }

    /// Size of the last page reply before compression, for the log line.
    func replyBytes(scoped: String) -> Int { lock.withLock { replySizes[scoped] ?? 0 } }

    func noteReplyBytes(_ count: Int, scoped: String) {
        lock.withLock {
            if replySizes.count >= Self.maxRemembered, replySizes[scoped] == nil { replySizes.removeAll() }
            replySizes[scoped] = count
        }
    }

    // MARK: Holes

    /// Reads the lines missing in a thread, one read at a time: more would only slow each other down on the link that caused the hole.
    /// `isNew` is false when a read was under way already.
    func closeGap(scoped: String, socketID: String, _ read: @escaping @Sendable () async -> Bool) -> (task: Task<Bool, Never>, isNew: Bool) {
        let key = Self.slot(socketID, scoped)
        return lock.withLock {
            if let running = gapReads[key] { return (running, false) }
            let task = Task {
                let didRead = await read()
                self.endGapRead(key)
                return didRead
            }
            gapReads[key] = task
            return (task, true)
        }
    }

    private func endGapRead(_ key: String) { lock.withLock { gapReads[key] = nil } }

    // MARK: Replays and first pages

    private static func slot(_ environmentID: String, _ key: String) -> String { "\(environmentID)|\(key)" }

    // MARK: Feeds

    func cursor(environmentID: String, key: String) -> ThreadFeedCursor? { lock.withLock { cursors[Self.slot(environmentID, key)] } }

    func setCursor(_ cursor: ThreadFeedCursor?, environmentID: String, key: String) {
        lock.withLock {
            let slot = Self.slot(environmentID, key)
            if cursors.count >= Self.maxRemembered, cursors[slot] == nil { cursors.removeAll() }
            cursors[slot] = cursor
        }
    }

    /// A live line moves the cursor of a feed that caught up. Before that the lines may still have a gap in front.
    func advanceCursor(to seq: UInt64, environmentID: String, key: String) {
        lock.withLock {
            let slot = Self.slot(environmentID, key)
            guard let current = cursors[slot], seq > current.seq else { return }
            cursors[slot] = ThreadFeedCursor(epoch: current.epoch, seq: seq)
        }
    }

    func noteFeed(environmentID: String, key: String, sentParamsJSON: String) {
        lock.withLock {
            let slot = Self.slot(environmentID, key)
            if sentParams.count >= Self.maxRemembered, sentParams[slot] == nil { sentParams.removeAll() }
            sentParams[slot] = sentParamsJSON
        }
    }

    func takeFeed(environmentID: String, key: String) -> String? { lock.withLock { sentParams.removeValue(forKey: Self.slot(environmentID, key)) } }

    func beginReplay(environmentID: String, key: String) { lock.withLock { _ = replaying.insert(Self.slot(environmentID, key)) } }
    func endReplay(environmentID: String, key: String) { lock.withLock { _ = replaying.remove(Self.slot(environmentID, key)) } }
    func isReplaying(environmentID: String, key: String) -> Bool { lock.withLock { replaying.contains(Self.slot(environmentID, key)) } }

    func holdSubscription(environmentID: String, key: String) { lock.withLock { holds[Self.slot(environmentID, key), default: 0] += 1 } }

    /// Ends one hold; true when it was the last and somebody asked for the subscription meanwhile.
    func releaseSubscription(environmentID: String, key: String) -> Bool {
        lock.withLock {
            let slot = Self.slot(environmentID, key), left = (holds[slot] ?? 1) - 1
            holds[slot] = left > 0 ? left : nil
            return left <= 0 && deferred.remove(slot) != nil
        }
    }

    /// True while a load holds this subscription back. It is then remembered for the release.
    func defersSubscription(environmentID: String, key: String) -> Bool {
        lock.withLock {
            let slot = Self.slot(environmentID, key)
            guard holds[slot] != nil else { return false }
            deferred.insert(slot)
            return true
        }
    }
}

private enum LiveThreadOpenAssociation {
    nonisolated(unsafe) static var key: UInt8 = 0
}

extension LiveGoatCoreClient {
    /// Must not be read while holding `lock`.
    var threadOpens: LiveThreadOpenState {
        lock.withLock {
            if let existing = objc_getAssociatedObject(self, &LiveThreadOpenAssociation.key) as? LiveThreadOpenState { return existing }
            let created = LiveThreadOpenState()
            objc_setAssociatedObject(self, &LiveThreadOpenAssociation.key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return created
        }
    }

    /// How `subscribedThreadsByEnv` names a thread: its id, after the machine for a relayed one.
    static func threadSubscriptionKey(rawThreadID: String, remoteNodeID: String?) -> String {
        guard let remoteNodeID, !remoteNodeID.isEmpty else { return rawThreadID }
        return "\(remoteNodeID)::\(rawThreadID)"
    }
}
