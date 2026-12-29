import Foundation

// MARK: - RN-Parity Hot-Shell Snapshot Persistence (512 KiB / 30 machines / 200 cards + bots)

public struct NativeHotShellMachineSummary: Codable, Sendable, Equatable {
    public let id: String
    public let name: String
    public let routeKind: String
    public let hostAddress: String?
    public let waiting: Int
    public let running: Int
}

public struct NativeHotShellCardSummary: Codable, Sendable, Equatable {
    public let id: String
    public let environmentID: String
    public let threadID: String
    public let projectID: String
    public let projectName: String
    public let machineName: String?
    public let title: String
    public let status: String
    public let isPinned: Bool
    public let isOwnedAgent: Bool
    public let unreadCount: Int
    public let updatedAtMs: Int64
    public var preview: String?
    /// What a coordinator's line says. Missing in snapshots saved by an older version.
    public var childCounts: ThreadChildCounts?
    /// Keeps a thread under the coordinator that started it.
    public var launchOrigin: ThreadLaunchOrigin?
    /// Missing in snapshots saved by an older version.
    public var externalJob: ExternalJobRef?

    func toThreadSummary(machineName fallbackMachineName: String) -> ThreadSummary {
        let resolvedStatus: ThreadListStatus = switch status {
        case "approval": .approval
        case "input": .input
        case "request": .request
        case "working": .working
        case "waiting": .waiting
        case "failed": .failed
        case "limited": .limited
        default: .ready
        }
        return ThreadSummary(
            id: id,
            title: title,
            projectName: projectName,
            machineName: fallbackMachineName,
            previewText: preview ?? "",
            runState: resolvedStatus.runState,
            unreadCount: unreadCount,
            isPinned: isPinned,
            isArchived: false,
            isOwnedAgent: isOwnedAgent,
            machineID: environmentID,
            status: resolvedStatus,
            projectID: projectID,
            projectTitle: projectName.isEmpty ? nil : projectName,
            updatedAt: updatedAtMs > 0 ? Date(timeIntervalSince1970: Double(updatedAtMs) / 1000.0) : nil,
            launchOrigin: launchOrigin,
            childCounts: childCounts ?? .zero,
            externalJob: externalJob
        )
    }
}

public struct NativeHotShellBotSummary: Codable, Sendable, Equatable {
    public let id: String
    public let environmentID: String
    public let name: String
    public let roleSummary: String
    public let activeThreadID: String?
    public let unreadCount: Int
    public let needsYou: Bool
    public let isOwnedAgent: Bool
    public let latestAnswerExcerpt: String?
    /// Missing in snapshots saved by an older version.
    public var isMain: Bool?
    /// Missing in snapshots saved by an older version.
    public var lastActivityAtMs: Int64?
    /// Its session thread and open chat tabs. Missing in snapshots saved by an older version.
    public var chatThreadIDs: [String]?

    func toBotRosterItem() -> BotRosterItem {
        var bot = BotRosterItem(
            id: id,
            name: name,
            roleSummary: roleSummary,
            machineID: environmentID,
            activityState: .idle,
            needsYou: needsYou,
            unreadCount: unreadCount,
            activeThreadID: activeThreadID,
            isOwnedAgent: isOwnedAgent,
            latestAnswerExcerpt: latestAnswerExcerpt
        )
        bot.isMain = isMain
        bot.lastActivityAt = lastActivityAtMs.map { Date(timeIntervalSince1970: Double($0) / 1_000) }
        bot.chatThreadIDs = chatThreadIDs ?? []
        return bot
    }
}

public struct NativeHotShellInboxCounts: Codable, Sendable, Equatable {
    public let needsYou: Int
    public let unread: Int
}

/// Compact cold-start shell snapshot matching RN `hotShellSnapshotCodec.ts` (`hot-shell:v1`):
/// max 512 KiB JSON UTF-8 (200 cards with full Korean titles and previews take about 360 KiB), max 30 machines, max 200
/// prioritized cards (rows of the list before the threads under them, then pinned > waiting > active > idle),
/// plus cached bot roster summaries so cold launch renders immediately before 0/21 sockets finish connecting.
public struct NativeHotShellSnapshot: Codable, Sendable, Equatable {
    public static let schemaVersion = 1
    public static let maxBytes = 512 * 1024
    public static let maxMachines = 30
    public static let maxCards = 200
    public static let maxBots = 30

    public let schemaVersion: Int
    public let savedAtMs: Int64
    public let activeMachineID: String?
    public var machines: [NativeHotShellMachineSummary]
    public var cards: [NativeHotShellCardSummary]
    public var bots: [NativeHotShellBotSummary]
    public let inboxCounts: NativeHotShellInboxCounts

    static func build(
        from snapshot: WorkspaceSnapshot, keeping saved: [ThreadSummary] = [], nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000.0)
    ) -> NativeHotShellSnapshot {
        let machines = Array(snapshot.machines.prefix(maxMachines)).map { m in
            NativeHotShellMachineSummary(
                id: m.id,
                name: String(m.name.prefix(48)),
                routeKind: m.routeKind.rawValue,
                hostAddress: m.hostAddress.isEmpty ? nil : String(m.hostAddress.prefix(128)),
                waiting: max(0, m.waitingCount ?? 0),
                running: max(0, m.runningCount ?? 0)
            )
        }
        func cardPriority(_ t: ThreadSummary) -> Int {
            if t.isPinned { return 0 }
            if [.approval, .input, .request, .waiting].contains(t.status) { return 1 }
            if t.status == .working { return 2 }
            return 3
        }
        let sortedCards = (snapshot.threads + saved)
            .filter { !$0.isArchived && !$0.isHiddenLineageChild }
            .sorted { lhs, rhs in
                let isChild = (lhs.launchOrigin?.kind == "launch", rhs.launchOrigin?.kind == "launch")
                if isChild.0 != isChild.1 { return isChild.1 }
                let lp = cardPriority(lhs)
                let rp = cardPriority(rhs)
                if lp != rp { return lp < rp }
                let lt = lhs.updatedAt?.timeIntervalSince1970 ?? 0
                let rt = rhs.updatedAt?.timeIntervalSince1970 ?? 0
                return lt > rt
            }
            .prefix(maxCards)
            .map { t -> NativeHotShellCardSummary in
                let rawID = HostScopedThreadID.rawThreadID(from: t.id)
                let statusStr: String = switch t.status {
                case .approval: "approval"
                case .input: "input"
                case .request: "request"
                case .working: "working"
                case .waiting: "waiting"
                case .failed: "failed"
                case .limited: "limited"
                case .ready: "ready"
                }
                return NativeHotShellCardSummary(
                    id: t.id,
                    environmentID: t.machineID,
                    threadID: rawID,
                    projectID: t.projectID,
                    projectName: String((t.projectTitle ?? t.projectName).prefix(64)),
                    machineName: String(t.machineName.prefix(48)),
                    title: String(t.title.prefix(120)),
                    status: statusStr,
                    isPinned: t.isPinned,
                    isOwnedAgent: t.isOwnedAgent,
                    unreadCount: max(0, t.unreadCount),
                    updatedAtMs: Int64(saturating: (t.updatedAt?.timeIntervalSince1970 ?? 0) * 1000.0),
                    preview: t.previewText.isEmpty ? nil : String(t.previewText.prefix(200)),
                    childCounts: t.childCounts == .zero ? nil : t.childCounts,
                    launchOrigin: t.launchOrigin,
                    externalJob: t.externalJob
                )
            }
        let bots = Array(snapshot.bots.prefix(maxBots)).map { b in
            NativeHotShellBotSummary(
                id: b.id,
                environmentID: b.machineID,
                name: String(b.name.prefix(48)),
                roleSummary: String(b.roleSummary.prefix(120)),
                activeThreadID: b.activeThreadID,
                unreadCount: max(0, b.unreadCount),
                needsYou: b.needsYou,
                isOwnedAgent: b.isOwnedAgent,
                latestAnswerExcerpt: b.latestAnswerExcerpt.map { String($0.prefix(160)) },
                isMain: b.isMain,
                lastActivityAtMs: b.lastActivityAt.map(BotRosterLayout.milliseconds),
                chatThreadIDs: b.chatThreadIDs
            )
        }
        return NativeHotShellSnapshot(
            schemaVersion: Self.schemaVersion,
            savedAtMs: nowMs,
            activeMachineID: snapshot.activeMachine?.id,
            machines: machines,
            cards: sortedCards,
            bots: bots,
            inboxCounts: NativeHotShellInboxCounts(
                needsYou: max(0, snapshot.needsYouCount),
                unread: snapshot.threads.reduce(0) { $0 + max(0, $1.unreadCount) }
            )
        )
    }

    /// Projects a cold-start `WorkspaceSnapshot` directly from persisted `hot-shell-v1.json`
    /// without opening SQLite, Keychain, or `LiveGoatCoreClient` (used by `WorkspaceViewModel`
    /// when `DeferredLiveGoatCoreClient` has not resolved yet on Frame 0).
    public func toColdWorkspaceSnapshot() -> WorkspaceSnapshot? {
        guard !machines.isEmpty || !cards.isEmpty || !bots.isEmpty else { return nil }
        let machineNameByID = Dictionary(
            machines.map { ($0.id, $0.name) },
            uniquingKeysWith: { first, _ in first }
        )
        let projectedThreads = cards.map { card in
            card.toThreadSummary(
                machineName: card.machineName ?? machineNameByID[card.environmentID] ?? card.environmentID
            )
        }
        let threadCountByMachine: [String: Int] = projectedThreads.reduce(into: [:]) { counts, thread in
            counts[thread.machineID, default: 0] += 1
        }
        let projectedMachines = machines.map { cached in
            let routeKind = ConnectionRouteKind(rawValue: cached.routeKind) ?? .penRelay
            return MachineSummary(
                id: cached.id,
                name: cached.name,
                transportLabel: cached.routeKind,
                status: .connecting,
                activeThreadCount: threadCountByMachine[cached.id] ?? 0,
                routeKind: routeKind,
                hostAddress: cached.hostAddress ?? "",
                waitingCount: cached.waiting,
                runningCount: cached.running
            )
        }
        let activeMachine = activeMachineID.flatMap { id in
            projectedMachines.first(where: { $0.id == id })
        } ?? projectedMachines.first
        let projectedBots = bots.map { $0.toBotRosterItem() }.withReach(of: projectedMachines)
        return WorkspaceSnapshot(
            accountInitials: "G2",
            activeMachine: activeMachine,
            machines: projectedMachines,
            bots: projectedBots,
            threads: projectedThreads,
            inboxItems: [],
            librarySections: LiveGoatCoreClientProjections.defaultLibrarySections(
                threadCount: projectedThreads.count,
                machineCount: projectedMachines.count
            )
        )
    }

    func removingMachine(id: String) -> NativeHotShellSnapshot {
        NativeHotShellSnapshot(
            schemaVersion: schemaVersion,
            savedAtMs: savedAtMs,
            activeMachineID: activeMachineID == id ? nil : activeMachineID,
            machines: machines.filter { $0.id != id },
            cards: cards.filter { $0.environmentID != id },
            bots: bots.filter { $0.environmentID != id },
            inboxCounts: inboxCounts
        )
    }

    /// Multi-pass compaction guaranteeing encoded UTF-8 JSON stays `<= maxBytes` (RN `compactHotShellSnapshot`).
    public func compactedData(maxBytes: Int = NativeHotShellSnapshot.maxBytes) -> (snapshot: NativeHotShellSnapshot, data: Data)? {
        let budget = max(256, maxBytes)
        let encoder = JSONEncoder()
        var candidate = self
        if candidate.machines.count > Self.maxMachines {
            candidate.machines = Array(candidate.machines.prefix(Self.maxMachines))
        }
        if candidate.cards.count > Self.maxCards {
            candidate.cards = Array(candidate.cards.prefix(Self.maxCards))
        }
        if candidate.bots.count > Self.maxBots {
            candidate.bots = Array(candidate.bots.prefix(Self.maxBots))
        }
        guard var data = try? encoder.encode(candidate) else { return nil }
        if data.count <= budget { return (candidate, data) }

        // Pass 1: drop optional card previews and bot excerpts
        candidate.cards = candidate.cards.map { var c = $0; c.preview = nil; return c }
        candidate.bots = candidate.bots.map {
            NativeHotShellBotSummary(
                id: $0.id, environmentID: $0.environmentID, name: $0.name, roleSummary: "",
                activeThreadID: $0.activeThreadID, unreadCount: $0.unreadCount, needsYou: $0.needsYou,
                isOwnedAgent: $0.isOwnedAgent, latestAnswerExcerpt: nil, isMain: $0.isMain, lastActivityAtMs: $0.lastActivityAtMs,
                chatThreadIDs: $0.chatThreadIDs
            )
        }
        if let d = try? encoder.encode(candidate) { data = d }
        if data.count <= budget { return (candidate, data) }

        // Pass 2: halve lower-priority cards until within budget
        while !candidate.cards.isEmpty && data.count > budget {
            candidate.cards = Array(candidate.cards.prefix(candidate.cards.count / 2))
            if let d = try? encoder.encode(candidate) { data = d } else { break }
        }
        if data.count <= budget { return (candidate, data) }

        // Pass 3: trim bots
        while !candidate.bots.isEmpty && data.count > budget {
            candidate.bots = Array(candidate.bots.prefix(candidate.bots.count / 2))
            if let d = try? encoder.encode(candidate) { data = d } else { break }
        }
        if data.count <= budget { return (candidate, data) }

        // Pass 4: trim machines
        while !candidate.machines.isEmpty && data.count > budget {
            candidate.machines = Array(candidate.machines.prefix(candidate.machines.count / 2))
            if let d = try? encoder.encode(candidate) { data = d } else { break }
        }
        return (candidate, data)
    }
}

/// Thread-safe disk or in-memory persistence store for `NativeHotShellSnapshot`.
public final class NativeHotShellSnapshotStore: @unchecked Sendable {
    /// Canonical filename shared by `GoatAppBootstrap` (writer) and `WorkspaceViewModel` (reader).
    public static let canonicalFileName = "goat-native-hot-shell.v1.json"

    private let fileURL: URL?
    private let lock = NSLock()
    private let ioQueue = DispatchQueue(label: "si.goat.native.hot-shell-store", qos: .utility)
    private var memorySnapshot: NativeHotShellSnapshot?

    /// Exposes the resolved persistence file URL (nil for in-memory stores).
    public var storageFileURL: URL? { fileURL }

    public init(fileURL: URL?) {
        self.fileURL = fileURL
    }

    public static func inMemory() -> NativeHotShellSnapshotStore {
        NativeHotShellSnapshotStore(fileURL: nil)
    }

    /// Canonical on-disk hot-shell snapshot path under `Application Support/goat-conversation-cache`
    /// (matching `GoatAppBootstrap.prepareConversationCacheDirectory` so writer and reader never diverge
    /// and iOS never purges the warm-start snapshot under `Caches/` pressure).
    public static func canonicalFileURL(
        bundleIdentifier: String,
        directoryOverride: URL? = nil,
        fileManager: FileManager = .default
    ) -> URL {
        let directory: URL
        if let directoryOverride {
            directory = directoryOverride
        } else if let appSupport = fileManager.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            directory = appSupport.appendingPathComponent("goat-conversation-cache", isDirectory: true)
        } else {
            let base = fileManager.urls(for: .cachesDirectory, in: .userDomainMask).first
                ?? fileManager.temporaryDirectory
            let safeBundle = bundleIdentifier.isEmpty ? "si.goat.mobile" : bundleIdentifier
            directory = base.appendingPathComponent("goat-hot-shell-\(safeBundle)", isDirectory: true)
        }
        return directory.appendingPathComponent(canonicalFileName)
    }

    public static func liveDefault(
        bundleIdentifier: String,
        directoryOverride: URL? = nil,
        fileManager: FileManager = .default
    ) -> NativeHotShellSnapshotStore {
        NativeHotShellSnapshotStore(
            fileURL: canonicalFileURL(
                bundleIdentifier: bundleIdentifier,
                directoryOverride: directoryOverride,
                fileManager: fileManager
            )
        )
    }

    /// Returns the already-loaded in-memory snapshot without performing disk I/O.
    public func readCached() -> NativeHotShellSnapshot? {
        lock.withLock { memorySnapshot }
    }

    /// Reads and decodes `hot-shell-v1.json` off-MainActor on the store's utility I/O queue,
    /// returning immediately from memory when already warmed.
    public func readAsync() async -> NativeHotShellSnapshot? {
        if let cached = lock.withLock({ memorySnapshot }) {
            return cached
        }
        guard fileURL != nil else { return nil }
        return await withCheckedContinuation { (continuation: CheckedContinuation<NativeHotShellSnapshot?, Never>) in
            ioQueue.async { [weak self] in
                guard let self else {
                    continuation.resume(returning: nil)
                    return
                }
                continuation.resume(returning: self.readSync())
            }
        }
    }

    /// Off-MainActor convenience helper projecting a cold-start `WorkspaceSnapshot` from disk.
    public func loadColdWorkspaceSnapshotAsync() async -> WorkspaceSnapshot? {
        await readAsync()?.toColdWorkspaceSnapshot()
    }

    public func readSync() -> NativeHotShellSnapshot? {
        if let cached = lock.withLock({ memorySnapshot }) {
            return cached
        }
        guard let fileURL,
              let data = try? Data(contentsOf: fileURL),
              data.count <= NativeHotShellSnapshot.maxBytes * 2,
              let decoded = try? JSONDecoder().decode(NativeHotShellSnapshot.self, from: data),
              decoded.schemaVersion == NativeHotShellSnapshot.schemaVersion else {
            return nil
        }
        lock.withLock { memorySnapshot = decoded }
        return decoded
    }

    public func writeSync(_ snapshot: NativeHotShellSnapshot, maxBytes: Int = NativeHotShellSnapshot.maxBytes) {
        guard let compacted = snapshot.compactedData(maxBytes: maxBytes) else { return }
        lock.withLock { memorySnapshot = compacted.snapshot }
        guard let fileURL else { return }
        let fileManager = FileManager.default
        var dir = fileURL.deletingLastPathComponent()
        #if os(iOS) || os(tvOS) || os(watchOS) || targetEnvironment(macCatalyst)
        let protectionAttrs: [FileAttributeKey: Any] = [
            .protectionKey: FileProtectionType.completeUntilFirstUserAuthentication,
        ]
        try? fileManager.createDirectory(at: dir, withIntermediateDirectories: true, attributes: protectionAttrs)
        #else
        try? fileManager.createDirectory(at: dir, withIntermediateDirectories: true)
        #endif
        var dirValues = URLResourceValues()
        dirValues.isExcludedFromBackup = true
        try? dir.setResourceValues(dirValues)
        try? compacted.data.write(to: fileURL, options: [.atomic])
        #if os(iOS) || os(tvOS) || os(watchOS) || targetEnvironment(macCatalyst)
        try? fileManager.setAttributes(protectionAttrs, ofItemAtPath: fileURL.path)
        #endif
        var mutableFileURL = fileURL
        var fileValues = URLResourceValues()
        fileValues.isExcludedFromBackup = true
        try? mutableFileURL.setResourceValues(fileValues)
    }

    public func writeAsync(_ snapshot: NativeHotShellSnapshot, maxBytes: Int = NativeHotShellSnapshot.maxBytes) {
        ioQueue.async { [weak self] in
            self?.writeSync(snapshot, maxBytes: maxBytes)
        }
    }

    public func clearSync() {
        lock.withLock { memorySnapshot = nil }
        if let fileURL {
            try? FileManager.default.removeItem(at: fileURL)
        }
    }
}
