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
    /// Threads whose feed caught up. Before that the log is read from the past, and a run that ends there says nothing about
    /// text whose run is not known yet.
    private var caughtUp: Set<String> = []

    /// Returns the text so far when it changed, and whether this is a new item.
    mutating func apply(_ delta: LiveToolOutputDelta, key: Key, runID: String?, order: UInt64) -> (text: String, isNew: Bool)? {
        guard !finished.contains(key), let text = texts.apply(delta, key: key) else { return nil }
        let isNew = entries[key] == nil
        if isNew {
            // While the log is read from the past, the run that looks open may be an earlier one.
            entries[key] = Entry(runID: caughtUp.contains(key.threadKey) ? runID : nil, startedAt: Date(), order: order)
        } else if entries[key]?.runID == nil, caughtUp.contains(key.threadKey) {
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

    mutating func finishRun(_ runID: String?, threadKey: String) {
        for (key, entry) in entries where key.threadKey == threadKey {
            guard let own = entry.runID else {
                if caughtUp.contains(threadKey) { _ = finish(key) }
                continue
            }
            if runID == nil || own == runID { _ = finish(key) }
        }
    }

    mutating func beginReplay(threadKey: String) { caughtUp.remove(threadKey) }

    /// The feed caught up. Items of other runs go. Their end was not seen, so text that still comes for them counts.
    mutating func settle(openRunID: String?, isCertain: Bool, threadKey: String) {
        caughtUp.insert(threadKey)
        guard openRunID != nil || isCertain else { return }
        for (key, entry) in entries where key.threadKey == threadKey {
            if let openRunID, entry.runID == nil || entry.runID == openRunID {
                entries[key]?.runID = openRunID
            } else {
                entries.removeValue(forKey: key)
                texts.remove { $0 == key }
            }
        }
    }

    /// The thread is gone or starts over, and its items may be sent again from the beginning.
    mutating func forget(where matches: (Key) -> Bool) {
        entries = entries.filter { !matches($0.key) }
        texts.remove(where: matches)
        finishedOrder.removeAll(where: matches)
        finished = Set(finishedOrder)
        caughtUp = caughtUp.filter { !matches(Key(threadKey: $0, itemID: "")) }
    }

    mutating func rename(_ transform: (String) -> String) {
        func renamed(_ key: Key) -> Key { Key(threadKey: transform(key.threadKey), itemID: key.itemID) }
        texts.rename(transform)
        entries = Dictionary(entries.map { (renamed($0.key), $0.value) }) { kept, _ in kept }
        finishedOrder = finishedOrder.map(renamed)
        finished = Set(finishedOrder)
        caughtUp = Set(caughtUp.map(transform))
    }
}

extension LiveThreadRuntimeStore {
    static let reasoningType = "reasoning"

    /// A feed of the thread opens, and its lines are sent before what happens now.
    func beginReplay(environmentID: String, subscriptionKey: String) {
        let parts = subscriptionKey.range(of: "::").map { (String(subscriptionKey[..<$0.lowerBound]), String(subscriptionKey[$0.upperBound...])) }
        lock.withLock {
            let target = canonicalThreadTargetLocked(environmentID: parts?.0 ?? environmentID, rawThreadID: parts?.1 ?? subscriptionKey)
            reasoning.beginReplay(threadKey: target.threadKey)
        }
    }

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
            reasoning.finishRun(runID, threadKey: threadKey)
            return nil
        }
        guard lineType == "item.completed", type == Self.reasoningType, let itemID else { return nil }
        return reasoning.finish(.init(threadKey: threadKey, itemID: itemID)).map {
            LiveRunningToolItem(itemID: itemID, runID: $0.runID ?? runID, startedAt: $0.startedAt, order: $0.order, completedSeq: nil, item: [:])
        }
    }

    /// The feed caught up. The text of what still runs follows, or came first on its own queue, so only other runs' items go.
    /// Without a fold or a card the host does not say which run is open (`replay.rs` leaves both out when the window holds a base
    /// line), and the run known from the lines counts.
    func settleReasoningLocked(activeRunID: String?, namesRun: Bool, threadKey: String) {
        reasoning.settle(
            openRunID: activeRunID ?? (namesRun ? nil : activeRunIDByEnvThread[threadKey]), isCertain: namesRun, threadKey: threadKey
        )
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
