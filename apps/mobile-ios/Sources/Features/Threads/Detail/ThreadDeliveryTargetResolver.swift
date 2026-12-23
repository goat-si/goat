import SwiftUI

// MARK: - Remote Report & Cross-Thread Target Resolution (RN `RemoteReportCard.tsx` parity)

public struct ThreadDeliveryResolvedTarget: Sendable, Equatable {
    /// Held thread title when known, else `nil` (callers fall back to `shortThreadIDLabel`).
    public let title: String?
    /// Canonical thread reference string passed to `goatOpenThreadReference` (`env::raw`, `goat2-remote:...`, or raw ID).
    public let openTargetID: String
    /// Resolved machine display name when available.
    public let machineName: String?
    /// The bot whose chat the thread is, when the roster holds it.
    public var bot: CrossThreadBot?

    public init(title: String?, openTargetID: String, machineName: String? = nil) {
        self.title = title
        self.openTargetID = openTargetID
        self.machineName = machineName
    }
}

public struct ThreadDeliveryContext: @unchecked Sendable {
    public let resolveThread: (@MainActor @Sendable (_ threadID: String, _ machine: String?) -> ThreadDeliveryResolvedTarget?)?
    public let boardID: String?
    public let openBoard: (() -> Void)?

    public init(
        resolveThread: (@MainActor @Sendable (_ threadID: String, _ machine: String?) -> ThreadDeliveryResolvedTarget?)? = nil,
        boardID: String? = nil,
        openBoard: (() -> Void)? = nil
    ) {
        self.resolveThread = resolveThread
        self.boardID = boardID
        self.openBoard = openBoard
    }
}

private struct ThreadDeliveryContextKey: EnvironmentKey {
    static let defaultValue: ThreadDeliveryContext? = nil
}

extension EnvironmentValues {
    var threadDeliveryContext: ThreadDeliveryContext? {
        get { self[ThreadDeliveryContextKey.self] }
        set { self[ThreadDeliveryContextKey.self] = newValue }
    }
}

/// Precomputed O(1) lookup index over workspace threads and machines maintained off the `@Observable`
/// graph on `WorkspaceViewModel` so `<remote_reports>` and internal-delivery cards resolve source
/// threads in O(1) during scroll without scanning all fleet threads or subscribing `View.body` to
/// workspace snapshot ticks.
public struct ThreadDeliveryThreadIndex: Sendable {
    struct IndexedThread: Sendable {
        let ordinal: Int
        let thread: ThreadSummary
        let remoteNodeID: String?
    }

    struct MachineEntry: Sendable {
        let id: String
        let ordinal: Int
    }

    public static let empty = ThreadDeliveryThreadIndex()

    let byFullID: [String: [IndexedThread]]
    let byStrippedID: [String: [IndexedThread]]
    let byRemoteRawID: [String: [IndexedThread]]
    let machineByExactID: [String: MachineEntry]
    let machineByLowercasedName: [String: MachineEntry]

    private init() {
        self.byFullID = [:]
        self.byStrippedID = [:]
        self.byRemoteRawID = [:]
        self.machineByExactID = [:]
        self.machineByLowercasedName = [:]
    }

    @MainActor
    public init(threads: [ThreadSummary], machines: [MachineSummary]) {
        var fullMap: [String: [IndexedThread]] = [:]
        var strippedMap: [String: [IndexedThread]] = [:]
        var remoteMap: [String: [IndexedThread]] = [:]
        fullMap.reserveCapacity(threads.count)
        strippedMap.reserveCapacity(threads.count)

        for (ordinal, thread) in threads.enumerated() {
            let stripped = HostScopedThreadID.rawThreadID(from: thread.id)
            let remote: (nodeID: String, rawThreadID: String)? = stripped.hasPrefix("goat2-remote:")
                ? WorkspaceViewModel.parseRemoteThreadComponents(stripped)
                : nil
            let entry = IndexedThread(
                ordinal: ordinal,
                thread: thread,
                remoteNodeID: remote?.nodeID
            )
            fullMap[thread.id, default: []].append(entry)
            strippedMap[stripped, default: []].append(entry)
            if let remote {
                remoteMap[remote.rawThreadID, default: []].append(entry)
            }
        }

        var exactMachineMap: [String: MachineEntry] = [:]
        var lowerNameMap: [String: MachineEntry] = [:]
        exactMachineMap.reserveCapacity(machines.count)
        lowerNameMap.reserveCapacity(machines.count)

        for (ordinal, machine) in machines.enumerated() {
            let entry = MachineEntry(id: machine.id, ordinal: ordinal)
            if exactMachineMap[machine.id] == nil {
                exactMachineMap[machine.id] = entry
            }
            let lowerName = machine.name.lowercased()
            if lowerNameMap[lowerName] == nil {
                lowerNameMap[lowerName] = entry
            }
        }

        self.byFullID = fullMap
        self.byStrippedID = strippedMap
        self.byRemoteRawID = remoteMap
        self.machineByExactID = exactMachineMap
        self.machineByLowercasedName = lowerNameMap
    }

    /// O(1) owning machine lookup for an exact thread ID.
    func machineID(forExactThreadID id: String) -> String? {
        byFullID[id]?.first?.thread.machineID
    }

    func resolveMachineID(for hint: String) -> String? {
        let exact = machineByExactID[hint]
        let byName = machineByLowercasedName[hint.lowercased()]
        switch (exact, byName) {
        case (let e?, let n?):
            return e.ordinal <= n.ordinal ? e.id : n.id
        case (let e?, nil):
            return e.id
        case (nil, let n?):
            return n.id
        case (nil, nil):
            return nil
        }
    }

    func matchingCandidates(for trimmedID: String) -> [IndexedThread] {
        let bucketA = byFullID[trimmedID]
        let bucketB = byStrippedID[trimmedID]
        let bucketC = byRemoteRawID[trimmedID]
        let bucketD: [IndexedThread]? = HostScopedThreadID.parse(trimmedID).flatMap { byStrippedID[$0.threadID] }

        // Fast path: 0 or 1 non-empty bucket avoids merging/sorting completely.
        var nonEmptyCount = 0
        var singleBucket: [IndexedThread]?
        if let b = bucketA, !b.isEmpty { nonEmptyCount += 1; singleBucket = b }
        if let b = bucketB, !b.isEmpty { nonEmptyCount += 1; singleBucket = b }
        if let b = bucketC, !b.isEmpty { nonEmptyCount += 1; singleBucket = b }
        if let b = bucketD, !b.isEmpty { nonEmptyCount += 1; singleBucket = b }

        if nonEmptyCount == 0 { return [] }
        if nonEmptyCount == 1, let singleBucket { return singleBucket }

        var seen = Set<Int>()
        var merged: [IndexedThread] = []
        for bucket in [bucketA, bucketB, bucketC, bucketD] {
            guard let bucket else { continue }
            for entry in bucket where seen.insert(entry.ordinal).inserted {
                merged.append(entry)
            }
        }
        merged.sort { $0.ordinal < $1.ordinal }
        return merged
    }
}

/// Pure RN `remoteReportTarget` / `findRemoteReportSource` / `decodeRemoteMachineThreadId` parity resolver:
/// matches held threads across direct and relayed remote-machine IDs (`goat2-remote:<node>:<raw>`),
/// returning the real thread title and an unambiguous open target.
@MainActor
public enum ThreadDeliveryTargetResolver {
    /// O(1) indexed resolver used on the scroll hot path (never scans the full fleet thread array).
    public static func resolve(
        threadID rawThreadID: String?,
        machine rawMachine: String?,
        index: ThreadDeliveryThreadIndex,
        currentEnvironmentID: String? = nil
    ) -> ThreadDeliveryResolvedTarget? {
        guard let rawThreadID else { return nil }
        let trimmedID = rawThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedID.isEmpty else { return nil }
        let trimmedMachine = rawMachine?.trimmingCharacters(in: .whitespacesAndNewlines)
        let normalizedMachine = (trimmedMachine?.isEmpty == false) ? trimmedMachine : nil
        let matchedMachineID = normalizedMachine.flatMap { index.resolveMachineID(for: $0) }
        let candidates = index.matchingCandidates(for: trimmedID)

        return finalizeResolution(
            trimmedID: trimmedID,
            normalizedMachine: normalizedMachine,
            matchedMachineID: matchedMachineID,
            candidates: candidates,
            currentEnvironmentID: currentEnvironmentID
        )
    }

    /// Array-based convenience overload preserved for direct callers and unit tests.
    public static func resolve(
        threadID rawThreadID: String?,
        machine rawMachine: String?,
        threads: [ThreadSummary],
        machines: [MachineSummary],
        currentEnvironmentID: String? = nil
    ) -> ThreadDeliveryResolvedTarget? {
        let index = ThreadDeliveryThreadIndex(threads: threads, machines: machines)
        return resolve(
            threadID: rawThreadID,
            machine: rawMachine,
            index: index,
            currentEnvironmentID: currentEnvironmentID
        )
    }

    private static func finalizeResolution(
        trimmedID: String,
        normalizedMachine: String?,
        matchedMachineID: String?,
        candidates: [ThreadDeliveryThreadIndex.IndexedThread],
        currentEnvironmentID: String?
    ) -> ThreadDeliveryResolvedTarget {
        func matchesMachine(_ entry: ThreadDeliveryThreadIndex.IndexedThread, hint: String) -> Bool {
            let thread = entry.thread
            if let matchedMachineID, thread.machineID == matchedMachineID { return true }
            if thread.machineID.caseInsensitiveCompare(hint) == .orderedSame { return true }
            if thread.machineName.caseInsensitiveCompare(hint) == .orderedSame { return true }
            if let remoteNodeID = entry.remoteNodeID,
               remoteNodeID.caseInsensitiveCompare(hint) == .orderedSame {
                return true
            }
            // Handle formatted `"macbookpro2 (uuid)"` linked environment labels.
            let machineNameLower = thread.machineName.lowercased()
            let hintLower = hint.lowercased()
            if !machineNameLower.isEmpty && (hintLower.hasPrefix("\(machineNameLower) (") || hintLower.contains(thread.machineID.lowercased())) {
                return true
            }
            return false
        }

        let chosenEntry: ThreadDeliveryThreadIndex.IndexedThread?
        if let hint = normalizedMachine {
            chosenEntry = candidates.first(where: { matchesMachine($0, hint: hint) })
                ?? (candidates.count == 1 ? candidates.first : nil)
        } else if let currentEnv = currentEnvironmentID, !currentEnv.isEmpty {
            chosenEntry = candidates.first(where: { $0.thread.machineID == currentEnv })
                ?? (candidates.count == 1 ? candidates.first : nil)
        } else {
            chosenEntry = candidates.first
        }

        if let chosen = chosenEntry?.thread {
            let cleanTitle = chosen.title.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedMachineName = chosen.machineName.trimmingCharacters(in: .whitespacesAndNewlines)
            let openID: String
            if HostScopedThreadID.parse(chosen.id) != nil || chosen.machineID.isEmpty {
                openID = chosen.id
            } else {
                openID = HostScopedThreadID.format(environmentID: chosen.machineID, threadID: chosen.id)
            }
            return ThreadDeliveryResolvedTarget(
                title: cleanTitle.isEmpty ? nil : cleanTitle,
                openTargetID: openID,
                machineName: resolvedMachineName.isEmpty ? normalizedMachine : resolvedMachineName
            )
        }

        // Not currently held in workspace list: still allow direct open via resolved machine scope or raw thread ID.
        if let matchedMachineID {
            let scoped = HostScopedThreadID.parse(trimmedID) != nil
                ? trimmedID
                : HostScopedThreadID.format(environmentID: matchedMachineID, threadID: trimmedID)
            return ThreadDeliveryResolvedTarget(title: nil, openTargetID: scoped, machineName: normalizedMachine)
        }
        return ThreadDeliveryResolvedTarget(title: nil, openTargetID: trimmedID, machineName: normalizedMachine)
    }
}
