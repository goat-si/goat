import Foundation

/// Notes when each live row and each message this phone sent first showed, per thread, from the frames the host sends.
/// LiveThreadTurnControlStore passes it every frame.
final class LiveThreadFirstSeenStore: @unchecked Sendable {
    static let shared = LiveThreadFirstSeenStore()
    /// RN FIRST_SEEN_CAP: a mark only matters while its run's rows are near a steer.
    static let maxMarks = 512
    static let maxThreads = 32

    struct ThreadKey: Hashable {
        let transport: String
        let node: String?
        let threadID: String
    }

    private struct Entry {
        var marks = ThreadFirstSeenMarks()
        var lastSeq: UInt64 = 0
        var epoch: String?
        var caughtUp = false
        var tick = 0
        var usedAt = 0
    }

    private struct Bucket {
        weak var client: LiveGoatCoreClient?
        var threads: [ThreadKey: Entry] = [:]
        var uses = 0
    }

    private let lock = NSLock()
    private var buckets: [ObjectIdentifier: Bucket] = [:]

    func ingest(frameType: String, root: [String: Any], transport: String, node: String?, client: LiveGoatCoreClient) {
        guard let threadID = ThreadTurnControlState.text(root["threadId"]) else { return }
        let key = ThreadKey(transport: transport, node: node, threadID: threadID)
        func seq(_ line: [String: Any]?) -> UInt64 { LiveGoatCoreClientProjections.uint64Value(line?["seq"]) ?? 0 }
        switch frameType {
        case "thread_event":
            let last = seq((root["line"] as? [String: Any]) ?? (root["event"] as? [String: Any]))
            update(key, client) { $0.lastSeq = max($0.lastSeq, last) }
        case "thread_event_batch":
            let lines = (root["lines"] as? [[String: Any]]) ?? (root["events"] as? [[String: Any]]) ?? []
            let last = lines.map(seq).max() ?? 0
            update(key, client) { $0.lastSeq = max($0.lastSeq, last) }
        case "thread_reset":
            // The host starts the thread's log over; its numbers no longer compare with the marks.
            update(key, client) { $0 = Entry() }
        case "thread_caught_up":
            let cursor = root["cursor"] as? [String: Any]
            let epoch = ThreadTurnControlState.text(cursor?["epoch"])
            update(key, client) {
                if let epoch, let known = $0.epoch, known != epoch { $0 = Entry() }
                $0.epoch = epoch ?? $0.epoch
                $0.lastSeq = max($0.lastSeq, seq(cursor))
                $0.caughtUp = true
            }
        case "item_started":
            guard let item = root["item"] as? [String: Any], let itemID = ThreadTurnControlState.text(item["id"]),
                  let runID = ThreadTurnControlState.text(item["runId"]) else { return }
            update(key, client) {
                guard $0.caughtUp else { return }
                Self.note(item: .init(runID: runID, itemID: itemID), in: &$0)
            }
        default:
            return
        }
    }

    /// The first text of a streaming item just showed.
    func noteItem(_ item: ThreadSteerOrderFacts.ItemKey, pageSeq: UInt64, thread: ThreadKey, client: LiveGoatCoreClient) {
        update(thread, client) {
            $0.lastSeq = max($0.lastSeq, pageSeq)
            Self.note(item: item, in: &$0)
        }
    }

    /// This phone's message just showed at the bottom of the thread.
    func noteSend(_ clientRequestID: String, pageSeq: UInt64, thread: ThreadKey, client: LiveGoatCoreClient) {
        update(thread, client) {
            $0.lastSeq = max($0.lastSeq, pageSeq)
            guard $0.marks.sends[clientRequestID] == nil else { return }
            $0.tick += 1
            $0.marks.sends[clientRequestID] = .init(afterSeq: $0.lastSeq, tick: $0.tick)
            $0.marks.keepNewest(Self.maxMarks)
        }
    }

    func marks(thread: ThreadKey, client: LiveGoatCoreClient) -> ThreadFirstSeenMarks {
        lock.withLock {
            guard let bucket = buckets[ObjectIdentifier(client)], bucket.client === client else { return .init() }
            return bucket.threads[thread]?.marks ?? .init()
        }
    }

    private static func note(item: ThreadSteerOrderFacts.ItemKey, in entry: inout Entry) {
        guard entry.marks.items[item] == nil else { return }
        entry.tick += 1
        entry.marks.items[item] = .init(afterSeq: entry.lastSeq, tick: entry.tick)
        entry.marks.keepNewest(maxMarks)
    }

    private func update(_ key: ThreadKey, _ client: LiveGoatCoreClient, _ change: (inout Entry) -> Void) {
        lock.withLock {
            let id = ObjectIdentifier(client)
            var bucket = buckets[id].flatMap { $0.client === client ? $0 : nil } ?? Bucket(client: client)
            bucket.uses += 1
            var entry = bucket.threads[key] ?? Entry()
            change(&entry)
            entry.usedAt = bucket.uses
            bucket.threads[key] = entry
            if bucket.threads.count > Self.maxThreads, let oldest = bucket.threads.min(by: { $0.value.usedAt < $1.value.usedAt })?.key {
                bucket.threads[oldest] = nil
            }
            if buckets[id] == nil { buckets = buckets.filter { $0.value.client != nil } }
            buckets[id] = bucket
        }
    }
}

extension LiveGoatCoreClient {
    /// What decides where each steer sits in this thread's feed. Empty when no steer is loaded.
    func threadSteerOrder(threadID: String, machineID: String?, streamingItemID: String?) -> ThreadSteerOrderFacts {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID),
              let page = historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID) else { return .empty }
        let activeRunID = Self.activeRunID(in: page.lines)
        return ThreadSteerOrderFacts.collect(
            lines: page.lines,
            running: frames.botSettings.runtimeStore.runningToolItems(
                environmentID: target.remoteMachineNodeID ?? target.logicalEnvironmentID, rawThreadID: target.wireThreadID
            ),
            marks: LiveThreadFirstSeenStore.shared.marks(thread: Self.firstSeenKey(target), client: self),
            activeRunID: activeRunID, streamingItemID: streamingItemID
        )
    }

    func noteStreamShown(itemID: String, threadID: String, machineID: String?) {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: machineID) else { return }
        let page = historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID)
        LiveThreadFirstSeenStore.shared.noteItem(
            .init(runID: Self.activeRunID(in: page?.lines ?? []), itemID: itemID),
            pageSeq: page?.newestSeq ?? 0, thread: Self.firstSeenKey(target), client: self
        )
    }

    func noteMessageSent(clientRequestID: String, threadID: String) {
        guard let target = try? resolveReadPageTarget(threadID: threadID, machineID: nil) else { return }
        LiveThreadFirstSeenStore.shared.noteSend(
            clientRequestID, pageSeq: historyPages.cachedParsedPage(scopedThreadID: target.cacheScopedID)?.newestSeq ?? 0,
            thread: Self.firstSeenKey(target), client: self
        )
    }

    private static func firstSeenKey(_ target: ReadPageTarget) -> LiveThreadFirstSeenStore.ThreadKey {
        .init(transport: target.transportEnvironmentID, node: target.remoteMachineNodeID, threadID: target.wireThreadID)
    }

    private static func activeRunID(in lines: [[String: Any]]) -> String? {
        for line in lines.reversed() {
            switch line["type"] as? String {
            case "run.started": return ThreadTurnControlState.text(line["runId"])
            case "run.finished": return nil
            case "checkpoint": return ThreadTurnControlState.text((line["fold"] as? [String: Any])?["activeRunId"])
            default: continue
            }
        }
        return nil
    }
}

extension ThreadDetailViewModel {
    /// Reads where each steer belongs. Runs after every load and when a new item starts to stream.
    func refreshSteerOrder() {
        guard let live = Self.readyLiveClient(client) else { return }
        let next = live.threadSteerOrder(threadID: threadID, machineID: machineID, streamingItemID: activeDeltaItemID)
        if turnControl.steerOrder != next { turnControl.steerOrder = next }
    }

    func noteStreamShown(itemID: String) {
        guard let live = Self.readyLiveClient(client) else { return }
        live.noteStreamShown(itemID: itemID, threadID: threadID, machineID: machineID)
        refreshSteerOrder()
    }
}
