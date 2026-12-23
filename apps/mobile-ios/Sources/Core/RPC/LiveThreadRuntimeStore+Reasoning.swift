import Foundation

/// Reasoning the agent writes now, by item. Codex reports no start for a reasoning item, so its text stream is the only sign of
/// it. The text has its own buffers: it is neither a reply nor tool output.
struct LiveReasoningTable: Sendable {
    typealias Key = LiveToolOutputTable.Key

    struct Entry: Sendable {
        /// Nil until the run is known.
        var runID: String?
        let startedAt: Date
        /// Arrival order among the running items.
        let order: UInt64
    }

    static let maxFinished = 128
    /// Rows show the start of a thought, so far more is kept than of a command's output.
    static let maxUTF16 = 131_072

    private(set) var entries: [Key: Entry] = [:]
    private(set) var texts = LiveToolOutputTable(limit: Self.maxUTF16)
    /// Items that ended. Text travels on another queue than log lines, so the last piece can arrive after the end.
    private var finished: Set<Key> = []
    private var finishedOrder: [Key] = []

    /// Returns the text so far when it changed, and whether this is a new item.
    mutating func apply(_ delta: LiveToolOutputDelta, key: Key, runID: String?, order: UInt64) -> (text: String, isNew: Bool)? {
        guard !finished.contains(key), let text = texts.apply(delta, key: key) else { return nil }
        let isNew = entries[key] == nil
        if isNew {
            entries[key] = Entry(runID: runID, startedAt: Date(), order: order)
        } else if entries[key]?.runID == nil {
            entries[key]?.runID = runID
        }
        // The text table drops its oldest buffers.
        entries = entries.filter { texts.buffers[$0.key] != nil }
        return (text, isNew)
    }

    /// Ends one item and returns what was known about it.
    mutating func finish(_ key: Key) -> Entry? {
        let entry = entries.removeValue(forKey: key)
        texts.remove { $0 == key }
        if finished.insert(key).inserted {
            finishedOrder.append(key)
            if finishedOrder.count > Self.maxFinished { finished.remove(finishedOrder.removeFirst()) }
        }
        return entry
    }

    mutating func finish(where matches: (Key, Entry) -> Bool) {
        for (key, entry) in entries where matches(key, entry) { _ = finish(key) }
    }

    /// The thread is gone or starts over, and its items may be sent again from the beginning.
    mutating func forget(where matches: (Key) -> Bool) {
        entries = entries.filter { !matches($0.key) }
        texts.remove(where: matches)
        finishedOrder.removeAll(where: matches)
        finished = Set(finishedOrder)
    }

    mutating func rename(_ transform: (String) -> String) {
        func renamed(_ key: Key) -> Key { Key(threadKey: transform(key.threadKey), itemID: key.itemID) }
        texts.rename(transform)
        entries = Dictionary(entries.map { (renamed($0.key), $0.value) }) { kept, _ in kept }
        finishedOrder = finishedOrder.map(renamed)
        finished = Set(finishedOrder)
    }
}

extension LiveThreadRuntimeStore {
    static let reasoningType = "reasoning"

    /// Keeps one piece of reasoning. `isNew` asks for a redraw, because the row is not there yet.
    func recordReasoning(_ delta: LiveToolOutputDelta) -> (threadKey: String, text: String, isNew: Bool)? {
        lock.withLock {
            let key = canonicalThreadTargetLocked(environmentID: delta.environmentID, rawThreadID: delta.threadID).threadKey
            runningToolOrder &+= 1
            return reasoning.apply(
                delta, key: .init(threadKey: key, itemID: delta.itemID), runID: activeRunIDByEnvThread[key], order: runningToolOrder
            ).map { (key, $0.text, $0.isNew) }
        }
    }

    /// Follows the log: an item or its run that ended has no live reasoning left. Returns the ended item as a running one, so
    /// that it stays on screen until a page holds its line.
    func endReasoningLocked(_ lineType: String, itemID: String?, type: String?, runID: String?, threadKey: String) -> LiveRunningToolItem? {
        if lineType == "run.finished" {
            reasoning.finish { $0.threadKey == threadKey && ($1.runID == nil || runID == nil || $1.runID == runID) }
            return nil
        }
        guard lineType == "item.completed", type == Self.reasoningType, let itemID else { return nil }
        return reasoning.finish(.init(threadKey: threadKey, itemID: itemID)).map {
            LiveRunningToolItem(itemID: itemID, runID: $0.runID ?? runID, startedAt: $0.startedAt, order: $0.order, completedSeq: nil, item: [:])
        }
    }

    /// The feed caught up. The text of what still runs follows, or came first on its own queue, so only other runs' items go.
    func settleReasoningLocked(activeRunID: String?, threadKey: String) {
        reasoning.finish { $0.threadKey == threadKey && (activeRunID == nil || ($1.runID != nil && $1.runID != activeRunID)) }
    }

    /// The thread's live reasoning as running items. Without an open run nothing thinks.
    func reasoningItemsLocked(threadKey: String) -> [LiveRunningToolItem] {
        guard let activeRunID = activeRunIDByEnvThread[threadKey] else { return [] }
        return reasoning.entries.compactMap { key, entry in
            guard key.threadKey == threadKey, entry.runID == nil || entry.runID == activeRunID,
                  let text = reasoning.texts.buffers[key]?.text, !text.isEmpty else { return nil }
            return LiveRunningToolItem(
                itemID: key.itemID, runID: activeRunID, startedAt: entry.startedAt, order: entry.order, completedSeq: nil,
                item: ["id": key.itemID, "runId": activeRunID, "type": Self.reasoningType, "status": "in_progress", "text": text]
            )
        }
    }
}
