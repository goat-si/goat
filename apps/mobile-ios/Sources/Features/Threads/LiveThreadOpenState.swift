import Foundation
import ObjectiveC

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
        /// A socket counts as delivering when it was heard from this recently.
        var activityWindow: Duration = .seconds(5)
        var poll: Duration = .milliseconds(250)
        /// A replay without `thread_caught_up` is over once the socket was silent this long, or after `replayLimit`.
        var replaySilence: Duration = .milliseconds(1_500)
        var replayLimit: Duration = .seconds(20)
        /// The models of another machine may delay its first page this long; they arrive as an update afterwards.
        var providerWait: Duration = .seconds(2)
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
    /// Loads that still wait for their first page, and the threads somebody wanted to subscribe meanwhile.
    private var holds: [String: Int] = [:]
    private var deferred: Set<String> = []
    private var followsFrames = false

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

    // MARK: Replays and first pages

    private static func slot(_ environmentID: String, _ key: String) -> String { "\(environmentID)|\(key)" }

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
