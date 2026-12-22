import Foundation

/// Full RN 1:1 port of `packages/client-runtime/src/goatBot/visibility.ts` (`goatBotObservationThreadKeys`,
/// `isGoatBotOwnWork`, `isGoatBotLaunch`, `isBotDispatchedWork`),
/// `apps/mobile/src/features/threads/goatBotThreadVisibility.ts` (`hiddenGoatBotThreadKeysAtom`), and
/// `apps/mobile/src/features/threads/threadListBotsFoldRows.ts` (`runningBotCodingThreads`).
public enum ThreadGoatBotVisibility {
    static let conversationPrefixes = [
        "goat-bot-session:", "channel-bot:", "channel-member-bot:",
    ]

    static let workerPrefixes = [
        "channel-worker:", "remote-channel-worker:",
    ]

    static let prefixes = conversationPrefixes + workerPrefixes

    private static let channelChildWorkPrefix = "channel-child-work:"

    /// Threads that run for a bot by their id: conversations and every task's worker.
    public static func isGoatBotThread(id: String) -> Bool {
        rawID(id, startsWithAnyOf: prefixes)
    }

    public static func isGoatBotConversationThread(id: String) -> Bool {
        rawID(id, startsWithAnyOf: conversationPrefixes)
    }

    public static func isChannelWorkerThread(id: String) -> Bool {
        rawID(id, startsWithAnyOf: workerPrefixes)
    }

    /// Compares bytes in place: every list projection asks this several times for every thread of the fleet.
    private static func rawID(_ id: String, startsWithAnyOf prefixes: [String]) -> Bool {
        let utf8 = id.utf8
        let raw: Substring.UTF8View
        switch HostScopedThreadID.scan(id) {
        case .unscoped: raw = utf8[...]
        case .scoped(_, let start): raw = utf8[utf8.index(utf8.startIndex, offsetBy: start)...]
        case .needsFullParse:
            let parsed = rawThreadID(id)
            return prefixes.contains { parsed.hasPrefix($0) }
        }
        return prefixes.contains { raw.starts(with: $0.utf8) }
    }

    /// True when the thread was promoted by the user into a regular user thread (stops bot visibility walks).
    public static func isPromoted(_ thread: ThreadSummary) -> Bool {
        thread.launchOrigin?.kind == "promotion" || thread.launchedBy == "promotion"
    }

    /// RN `isGoatBotLaunch` (`visibility.ts:57-66`).
    public static func isGoatBotLaunch(
        _ origin: ThreadLaunchOrigin?,
        launchedBy: String?,
        fallbackMachineID: String? = nil,
        knownBotSessionThreadIDs: Set<String> = []
    ) -> Bool {
        if let origin {
            guard origin.kind == "launch", origin.via != "delegate_task" else { return false }
            if let workKind = origin.workKind, !workKind.isEmpty { return true }
            return isGoatBotConversationThread(id: origin.threadID)
                || isChannelWorkerThread(id: origin.threadID)
                || matchesKnownBotSession(
                    id: origin.threadID,
                    machineID: origin.environmentID ?? fallbackMachineID,
                    known: knownBotSessionThreadIDs
                )
        }
        guard let launchedBy, !launchedBy.isEmpty, launchedBy != "promotion" else { return false }
        return isGoatBotThread(id: launchedBy)
            || matchesKnownBotSession(id: launchedBy, machineID: fallbackMachineID, known: knownBotSessionThreadIDs)
    }

    /// RN `isGoatBotOwnWork` (`visibility.ts:74-88`).
    public static func isGoatBotOwnWork(
        _ thread: ThreadSummary,
        knownBotSessionThreadIDs: Set<String> = []
    ) -> Bool {
        if isPromoted(thread) { return false }
        if thread.botWorkKind == "general" { return true }
        if isChannelWorkerThread(id: thread.id) { return true }
        if let origin = thread.launchOrigin {
            guard origin.kind == "launch", origin.via != "delegate_task" else { return false }
            if let workKind = origin.workKind, !workKind.isEmpty {
                return workKind == "chore"
            }
            return rawThreadID(thread.id).hasPrefix(channelChildWorkPrefix)
                && isGoatBotLaunch(
                    origin,
                    launchedBy: thread.launchedBy,
                    fallbackMachineID: thread.machineID,
                    knownBotSessionThreadIDs: knownBotSessionThreadIDs
                )
        }
        return false
    }

    /// RN `isBotDispatchedWork` (`visibility.ts:127-132`): any thread dispatched by a bot
    /// (`botWorkKind != nil`, worker/chore, or bot launch), excluding user-promoted threads.
    public static func isBotDispatchedWork(
        _ thread: ThreadSummary,
        knownBotSessionThreadIDs: Set<String> = []
    ) -> Bool {
        guard !isPromoted(thread) else { return false }
        if let workKind = thread.botWorkKind, !workKind.isEmpty { return true }
        if isGoatBotOwnWork(thread, knownBotSessionThreadIDs: knownBotSessionThreadIDs) { return true }
        return isGoatBotLaunch(
            thread.launchOrigin,
            launchedBy: thread.launchedBy,
            fallbackMachineID: thread.machineID,
            knownBotSessionThreadIDs: knownBotSessionThreadIDs
        )
    }

    /// RN `runningBotCodingThreads` predicate (`threadListBotsFoldRows.ts:10-24`):
    /// non-archived, non-side-chat, non-promoted thread with `botWorkKind == "coding"` and an active run.
    public static func isRunningBotCodingThread(
        _ thread: ThreadSummary,
        lifecycle: ThreadListLifecycle? = nil
    ) -> Bool {
        guard !thread.isArchived,
              thread.sideChatOfThreadID == nil,
              !isPromoted(thread),
              thread.botWorkKind == "coding" else {
            return false
        }
        switch thread.status {
        case .working, .waiting, .approval, .input:
            return true
        case .ready:
            return lifecycle?.isWorking == true || lifecycle?.isWaiting == true
        case .request, .failed, .limited:
            return lifecycle?.isWorking == true
        }
    }

    /// RN `runningBotCodingThreads` (`threadListBotsFoldRows.ts:10-24`): newest running bot coding thread first.
    public static func runningBotCodingThreads(
        in threads: [ThreadSummary],
        lifecycle: ThreadListLifecycleSnapshot = .empty,
        machineID: String? = nil
    ) -> [ThreadSummary] {
        let running = threads.filter { thread in
            if let machineID, thread.machineID != machineID { return false }
            return isRunningBotCodingThread(thread, lifecycle: lifecycle.lifecycle(for: thread.id))
        }
        return running.sorted { lhs, rhs in
            let leftAt = lhs.updatedAt ?? lhs.lastPromptAt ?? .distantPast
            let rightAt = rhs.updatedAt ?? rhs.lastPromptAt ?? .distantPast
            if leftAt != rightAt { return leftAt > rightAt }
            return lhs.id < rhs.id
        }
    }

    /// RN `hiddenGoatBotThreadKeysAtom` (`goatBotThreadVisibility.ts:17-57`) +
    /// `goatBotObservationThreadKeys` (`visibility.ts:165-225`):
    /// Returns the exact set of thread IDs (as stored in `threads[i].id`) to keep out of
    /// Priority, Threads, Working, Snoozed, and Settled:
    /// 1. Every thread currently in the `> Bots · N running` fold and its subagent/delegated children
    ///    (always excluded even when `hidesObservationThreads == false`, so a thread is never in both).
    /// 2. When `hidesObservationThreads == true`, every bot conversation (`botSession == true`,
    ///    bot ID prefix, or matching `knownBotSessionThreadIDs`), every bot-dispatched thread
    ///    (`botWorkKind != nil`, worker/chore, or bot launch), and every subagent/launched/side-chat
    ///    descendant below them (stopping at `"promotion"`).
    public static func hiddenBotThreadIDs(
        in threads: [ThreadSummary],
        knownBotSessionThreadIDs: Set<String> = [],
        hidesObservationThreads: Bool = true,
        foldedBotThreadIDs: Set<String> = []
    ) -> Set<String> {
        guard !threads.isEmpty else { return [] }

        let loadedIDs = Set(threads.lazy.map(\.id))
        // Parents are normally named by a loaded id, so the raw-id maps are built only when one is not.
        lazy var rawIndex = RawThreadIndex(threads)

        func resolveLoadedID(machineID: String, targetID: String) -> String? {
            if loadedIDs.contains(targetID) { return targetID }
            return rawIndex.resolve(machineID: machineID, rawID: rawThreadID(targetID))
        }

        // 1. Folded `Bots · N running` threads + their subagent/delegated children (always excluded).
        var folded = foldedBotThreadIDs
        if !folded.isEmpty {
            var changed = true
            while changed {
                changed = false
                for thread in threads where !folded.contains(thread.id) && !isPromoted(thread) {
                    var matchedParent = false
                    if let parent = thread.parentThreadID, !parent.isEmpty,
                       let resolved = resolveLoadedID(machineID: thread.machineID, targetID: parent),
                       folded.contains(resolved) {
                        matchedParent = true
                    }
                    if !matchedParent,
                       thread.lineageRelationship == "subagent",
                       let parent = thread.lineageParentThreadID, !parent.isEmpty,
                       let resolved = resolveLoadedID(machineID: thread.machineID, targetID: parent),
                       folded.contains(resolved) {
                        matchedParent = true
                    }
                    if !matchedParent,
                       let origin = thread.launchOrigin,
                       origin.kind == "launch",
                       origin.via == "delegate_task",
                       let resolved = resolveLoadedID(
                           machineID: origin.environmentID ?? thread.machineID,
                           targetID: origin.threadID
                       ),
                       folded.contains(resolved) {
                        matchedParent = true
                    }
                    if matchedParent {
                        folded.insert(thread.id)
                        changed = true
                    }
                }
            }
        }

        guard hidesObservationThreads else { return folded }

        // 2. Full observation closure (`visibility.ts:186-225`).
        var seeds = folded
        var childrenByParentKey: [String: [String]] = [:]

        func parentKey(machineID: String, targetID: String) -> String {
            if let loaded = resolveLoadedID(machineID: machineID, targetID: targetID) {
                return loaded
            }
            return machineRawKey(machineID: machineID, rawID: rawThreadID(targetID))
        }

        for thread in threads {
            // RN `visibility.ts:196-205`: unconditional ID seeding uses conversation prefixes only;
            // `channel-worker:` / `remote-channel-worker:` go through `isBotDispatchedWork` so
            // user-promoted worker threads and their children remain visible.
            let isBotSeed = isGoatBotConversationThread(id: thread.id)
                || thread.botSession == true
                || matchesKnownBotSession(id: thread.id, machineID: thread.machineID, known: knownBotSessionThreadIDs)
                || isBotDispatchedWork(thread, knownBotSessionThreadIDs: knownBotSessionThreadIDs)
            if isBotSeed {
                seeds.insert(thread.id)
                continue
            }
            guard !isPromoted(thread) else { continue }

            var parents: [(machineID: String, targetID: String)] = []
            if let parent = thread.parentThreadID, !parent.isEmpty {
                parents.append((thread.machineID, parent))
            }
            if let lineageParent = thread.lineageParentThreadID,
               !lineageParent.isEmpty,
               lineageParent != thread.parentThreadID,
               thread.lineageRelationship != "fork" {
                parents.append((thread.machineID, lineageParent))
            }
            if let origin = thread.launchOrigin, origin.kind == "launch" {
                parents.append((origin.environmentID ?? thread.machineID, origin.threadID))
            }
            if let mainThread = thread.sideChatOfThreadID, !mainThread.isEmpty {
                parents.append((thread.machineID, mainThread))
            }

            for parent in parents {
                let key = parentKey(machineID: parent.machineID, targetID: parent.targetID)
                if !loadedIDs.contains(key),
                   isGoatBotThread(id: parent.targetID)
                    || matchesKnownBotSession(id: parent.targetID, machineID: parent.machineID, known: knownBotSessionThreadIDs) {
                    seeds.insert(key)
                }
                childrenByParentKey[key, default: []].append(thread.id)
            }
        }

        var hidden = seeds
        var stack = Array(seeds)
        while let current = stack.popLast() {
            for child in childrenByParentKey[current] ?? [] where hidden.insert(child).inserted {
                stack.append(child)
            }
        }
        return hidden.intersection(loadedIDs)
    }

    /// Threads by machine and raw id, for parents named without (or with another) host scope.
    private struct RawThreadIndex {
        private var byMachineRaw: [String: String] = [:]
        /// The one thread with this raw id, or nil when several machines share it.
        private var uniqueByRaw: [String: String?] = [:]

        init(_ threads: [ThreadSummary]) {
            byMachineRaw.reserveCapacity(threads.count)
            uniqueByRaw.reserveCapacity(threads.count)
            for thread in threads {
                let raw = rawThreadID(thread.id)
                byMachineRaw[machineRawKey(machineID: thread.machineID, rawID: raw)] = thread.id
                uniqueByRaw[raw] = uniqueByRaw.keys.contains(raw) ? .some(nil) : .some(thread.id)
            }
        }

        func resolve(machineID: String, rawID: String) -> String? {
            byMachineRaw[machineRawKey(machineID: machineID, rawID: rawID)] ?? uniqueByRaw[rawID].flatMap { $0 }
        }
    }

    private static func matchesKnownBotSession(
        id: String,
        machineID: String?,
        known: Set<String>
    ) -> Bool {
        guard !known.isEmpty else { return false }
        if known.contains(id) { return true }
        let raw = rawThreadID(id)
        if known.contains(raw) { return true }
        if let machineID, !machineID.isEmpty {
            // An id already scoped to this machine is the key checked first.
            if id.utf8.count == machineID.utf8.count + 2 + raw.utf8.count, id.utf8.starts(with: machineID.utf8) { return false }
            let scoped = HostScopedThreadID.format(environmentID: machineID, threadID: raw)
            if known.contains(scoped) { return true }
        }
        return false
    }

    private static func machineRawKey(machineID: String, rawID: String) -> String {
        "\(machineID)\u{0000}\(rawID)"
    }

    /// The host's own thread id: the live client scopes ids to their host as `<environment>::<raw id>`.
    static func rawThreadID(_ id: String) -> String {
        switch HostScopedThreadID.scan(id) {
        case .unscoped, .scoped: return HostScopedThreadID.rawThreadID(from: id)
        case .needsFullParse: break
        }
        guard let range = id.range(of: "::") else { return id }
        return String(id[range.upperBound...])
    }
}
