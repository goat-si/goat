import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension Notification.Name {
    /// The running work of a thread changed. `userInfo` names it with `environmentId` and `threadId`.
    static let goatLiveThreadWorkDidChange = Notification.Name("si.goat.native.liveThreadWorkDidChange")
}

/// The native subagents and workflows that run now in one thread.
struct ThreadLiveWork: Sendable, Equatable {
    var items: [FfiLiveWork] = []
    /// Running tasks the host left out of `items`.
    var hiddenCount: UInt32 = 0

    var isEmpty: Bool { items.isEmpty && hiddenCount == 0 }
}

/// The part of `LiveWorkHandle` the store uses, so a Mac test can watch it without the core.
protocol LiveWorkReading: AnyObject, Sendable {
    func subscribed(subId: String)
    func applyFrameJson(frameJson: String) -> Bool
    func items() -> [FfiLiveWork]
    func hiddenCount() -> UInt32
}

extension LiveWorkHandle: LiveWorkReading {}

/// Feeds `thread_live_work` to the core, one handle per open thread. The core decides which frames count.
final class LiveThreadWorkStore: @unchecked Sendable {
    static let shared = LiveThreadWorkStore()
    private static let maxThreads = 64

    private struct Key: Hashable { let environmentID, threadID: String }
    private struct Entry { let transportID: String, handle: any LiveWorkReading; var work = ThreadLiveWork() }

    private let lock = NSLock()
    private let makeHandle: @Sendable () -> any LiveWorkReading
    private var entries: [Key: Entry] = [:]
    private var order: [Key] = []

    init(makeHandle: @escaping @Sendable () -> any LiveWorkReading = { LiveWorkHandle() }) { self.makeHandle = makeHandle }

    func work(environmentID: String, threadID: String) -> ThreadLiveWork {
        let parsed = ComposerRemoteThreadIDParser.parse(threadID)
        let key = Key(environmentID: parsed.remoteNodeID ?? environmentID, threadID: parsed.rawThreadID)
        return lock.withLock { entries[key]?.work ?? ThreadLiveWork() }
    }

    /// `thread_caught_up`: the host sends its running work after it, and nothing when nothing runs.
    func caughtUp(environmentID: String, transportID: String, threadID: String, subID: String) {
        let key = Key(environmentID: environmentID, threadID: threadID)
        let hadWork = lock.withLock {
            let old = entries[key]
            var entry = Entry(transportID: transportID, handle: old?.handle ?? makeHandle())
            entry.handle.subscribed(subId: subID)
            entry.work = ThreadLiveWork()
            entries[key] = entry
            order.removeAll { $0 == key }
            order.append(key)
            if order.count > Self.maxThreads { entries.removeValue(forKey: order.removeFirst()) }
            return old?.work.isEmpty == false
        }
        if hadWork { announce([key]) }
    }

    func apply(frameJSON: String, environmentID: String, threadID: String) {
        let key = Key(environmentID: environmentID, threadID: threadID)
        let changed = lock.withLock {
            guard var entry = entries[key], entry.handle.applyFrameJson(frameJson: frameJSON) else { return false }
            let work = ThreadLiveWork(items: entry.handle.items(), hiddenCount: entry.handle.hiddenCount())
            guard work != entry.work else { return false }
            entry.work = work
            entries[key] = entry
            return true
        }
        if changed { announce([key]) }
    }

    /// The connection ended, so nothing says any more what runs.
    func disconnected(transportID: String) {
        let gone = lock.withLock {
            let keys = entries.filter { $0.value.transportID == transportID }
            for key in keys.keys { entries.removeValue(forKey: key) }
            order.removeAll { keys[$0] != nil }
            return keys.filter { !$0.value.work.isEmpty }.map(\.key)
        }
        announce(gone)
    }

    private func announce(_ keys: [Key]) {
        for key in keys {
            NotificationCenter.default.post(
                name: .goatLiveThreadWorkDidChange, object: self, userInfo: ["environmentId": key.environmentID, "threadId": key.threadID]
            )
        }
    }
}
