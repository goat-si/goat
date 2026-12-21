import Foundation

/// RN-parity `CardCursor` + atomic baseline persistence & reconciliation store
/// (`packages/goat2-client/src/cardSync.ts` & `packages/client-runtime/src/goat2/shellMethod.ts`):
/// - Keeps in-memory `CardCursor` per environment across same-process reconnects (even for huge
///   9,597-card hosts whose disk baseline exceeds the 512 KiB cap).
/// - For hosts whose complete raw `ThreadCard` set (local + relayed) fits within `maxBaselineBytes`
///   (512 KiB, matching RN), persists `{ cursorJSON, rawCardJSONs }` atomically in a single file
///   so cold starts resume via `subscribe_cards(after: <cursor>)` with 100% lossless lifecycles,
///   projects, fold lineage, pins, previews, and remote peer cards.
/// - Serializes all disk writes on `ioQueue` with a monotonic generation inside `lock` so async
///   writes can NEVER race out of order to resurrect a cleared or `4401`-revoked cursor.
public final class LiveCardCursorStore: @unchecked Sendable {
    public static let maxBaselineBytes = 512 * 1024

    struct AtomicCardBaseline: Codable, Sendable, Equatable {
        let cursorJSON: String
        let rawCardJSONs: [String]
    }

    private let fileURL: URL?
    private let maxBaselineBytes: Int
    private let lock = NSLock()
    private let ioQueue = DispatchQueue(label: "si.goat.native.card-cursor-store", qos: .utility)
    /// In-memory cursor for same-process reconnects (all hosts, regardless of card count).
    private var cursorsByEnv: [String: String] = [:]
    /// Atomically paired `(cursor + complete raw cards)` persisted on disk when `<= maxBaselineBytes`.
    private var baselinesByEnv: [String: AtomicCardBaseline] = [:]
    private var loadedFromDisk = false
    private var persistGeneration: UInt64 = 0

    public init(fileURL: URL?, maxBaselineBytes: Int = LiveCardCursorStore.maxBaselineBytes) {
        self.fileURL = fileURL
        self.maxBaselineBytes = max(1024, maxBaselineBytes)
    }

    public static func inMemory(maxBaselineBytes: Int = LiveCardCursorStore.maxBaselineBytes) -> LiveCardCursorStore {
        LiveCardCursorStore(fileURL: nil, maxBaselineBytes: maxBaselineBytes)
    }

    public static func liveDefault(bundleIdentifier: String) -> LiveCardCursorStore {
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        let safeBundle = bundleIdentifier.isEmpty ? "si.goat.mobile" : bundleIdentifier
        let url = base
            .appendingPathComponent("goat-hot-shell-\(safeBundle)", isDirectory: true)
            .appendingPathComponent("card-cursors-v2.json")
        return LiveCardCursorStore(fileURL: url)
    }

    /// Returns the in-memory cursor for `environmentID` (used for same-process reconnects and tests).
    func cursor(for environmentID: String) -> String? {
        ensureLoadedFromDisk()
        return lock.withLock { cursorsByEnv[environmentID] ?? baselinesByEnv[environmentID]?.cursorJSON }
    }

    /// Returns the atomically paired `(cursor + complete raw ThreadCard JSONs)` for cold-start resume,
    /// or `nil` when no lossless atomic baseline exists (never sends a cursor without its matching cards).
    func coldStartBaseline(for environmentID: String) -> AtomicCardBaseline? {
        ensureLoadedFromDisk()
        return lock.withLock {
            guard let baseline = baselinesByEnv[environmentID],
                  !baseline.cursorJSON.isEmpty,
                  !baseline.rawCardJSONs.isEmpty else {
                return nil
            }
            return baseline
        }
    }

    @discardableResult
    func recordCaughtUp(
        environmentID: String,
        cursorObject: [String: Any],
        isDelta: Bool,
        rawCardsForAtomicBaseline: [String]? = nil
    ) -> String? {
        ensureLoadedFromDisk()
        return lock.withLock {
            let previous = cursorsByEnv[environmentID] ?? baselinesByEnv[environmentID]?.cursorJSON
            guard let next = Self.applyCaughtUp(
                heldJSON: previous,
                incomingCursor: cursorObject,
                isDelta: isDelta
            ) else {
                return nil
            }
            cursorsByEnv[environmentID] = next

            let nextBaseline: AtomicCardBaseline?
            if let rawCards = rawCardsForAtomicBaseline, !rawCards.isEmpty {
                let totalBytes = rawCards.reduce(next.utf8.count) { $0 + $1.utf8.count }
                nextBaseline = (totalBytes <= maxBaselineBytes)
                    ? AtomicCardBaseline(cursorJSON: next, rawCardJSONs: rawCards)
                    : nil
            } else {
                nextBaseline = nil
            }
            let baselineChanged = (baselinesByEnv[environmentID] != nextBaseline)
            if baselineChanged {
                if let nextBaseline {
                    baselinesByEnv[environmentID] = nextBaseline
                } else {
                    baselinesByEnv.removeValue(forKey: environmentID)
                }
                schedulePersistLocked()
            }
            return next
        }
    }

    @discardableResult
    func removeRemote(
        environmentID: String,
        remoteNodeID: String,
        remainingRawCards: [String]? = nil
    ) -> String? {
        ensureLoadedFromDisk()
        return lock.withLock {
            guard let previous = cursorsByEnv[environmentID] ?? baselinesByEnv[environmentID]?.cursorJSON else {
                return nil
            }
            let next = Self.removingRemote(from: previous, nodeID: remoteNodeID)
            if let next {
                cursorsByEnv[environmentID] = next
            } else {
                cursorsByEnv.removeValue(forKey: environmentID)
            }
            let nextBaseline: AtomicCardBaseline?
            if let next, let rawCards = remainingRawCards, !rawCards.isEmpty {
                let totalBytes = rawCards.reduce(next.utf8.count) { $0 + $1.utf8.count }
                nextBaseline = (totalBytes <= maxBaselineBytes)
                    ? AtomicCardBaseline(cursorJSON: next, rawCardJSONs: rawCards)
                    : nil
            } else {
                nextBaseline = nil
            }
            if baselinesByEnv[environmentID] != nextBaseline {
                if let nextBaseline {
                    baselinesByEnv[environmentID] = nextBaseline
                } else {
                    baselinesByEnv.removeValue(forKey: environmentID)
                }
                schedulePersistLocked()
            }
            return next
        }
    }

    func clear(environmentID: String) {
        ensureLoadedFromDisk()
        lock.withLock {
            cursorsByEnv.removeValue(forKey: environmentID)
            if baselinesByEnv.removeValue(forKey: environmentID) != nil {
                schedulePersistLocked()
            }
        }
    }

    func clearAll() {
        lock.withLock {
            loadedFromDisk = true
            cursorsByEnv.removeAll()
            let hadBaselines = !baselinesByEnv.isEmpty
            baselinesByEnv.removeAll()
            if hadBaselines || fileURL != nil {
                scheduleRemoveAllLocked()
            }
        }
    }

    /// Waits for all queued async disk writes on `ioQueue` to complete (used by deterministic tests).
    func waitUntilPersistedForTesting() async {
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            ioQueue.async { cont.resume() }
        }
    }

    /// Mirrors `packages/goat2-client/src/cardSync.ts:applyCardCursorCaughtUp`:
    /// merges `remotes` by `nodeId` (sorted ascending) when `isDelta == true`, otherwise adopts `incomingCursor`.
    static func applyCaughtUp(
        heldJSON: String?,
        incomingCursor: [String: Any],
        isDelta: Bool
    ) -> String? {
        guard let epoch = (incomingCursor["epoch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !epoch.isEmpty,
              LiveGoatCoreClientProjections.uint64Value(incomingCursor["cardSeq"]) != nil else {
            return nil
        }
        if !isDelta {
            return encodeNormalizedCursor(incomingCursor)
        }
        let heldObj = heldJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        var byNode: [String: [String: Any]] = [:]
        if let heldRemotes = heldObj?["remotes"] as? [[String: Any]] {
            for remote in heldRemotes {
                if let nodeID = (remote["nodeId"] as? String), !nodeID.isEmpty {
                    byNode[nodeID] = remote
                }
            }
        }
        if let incomingRemotes = incomingCursor["remotes"] as? [[String: Any]] {
            for remote in incomingRemotes {
                if let nodeID = (remote["nodeId"] as? String), !nodeID.isEmpty {
                    byNode[nodeID] = remote
                }
            }
        }
        var merged = incomingCursor
        if !byNode.isEmpty {
            merged["remotes"] = byNode.keys.sorted().compactMap { byNode[$0] }
        } else {
            merged.removeValue(forKey: "remotes")
        }
        return encodeNormalizedCursor(merged)
    }

    /// Mirrors `packages/goat2-client/src/cardSync.ts:removeRemoteFromCardCursor`.
    static func removingRemote(from heldJSON: String?, nodeID: String) -> String? {
        guard let heldJSON, !nodeID.isEmpty,
              var obj = LiveGoatCoreClientProjections.parseJSONObject(heldJSON) else {
            return heldJSON
        }
        guard let remotes = obj["remotes"] as? [[String: Any]],
              remotes.contains(where: { ($0["nodeId"] as? String) == nodeID }) else {
            return heldJSON
        }
        let filtered = remotes.filter { ($0["nodeId"] as? String) != nodeID }
        if filtered.isEmpty {
            obj.removeValue(forKey: "remotes")
        } else {
            obj["remotes"] = filtered
        }
        return encodeNormalizedCursor(obj)
    }

    private static func encodeNormalizedCursor(_ cursorObject: [String: Any]) -> String? {
        guard JSONSerialization.isValidJSONObject(cursorObject),
              let data = try? JSONSerialization.data(withJSONObject: cursorObject, options: [.sortedKeys]),
              let text = String(data: data, encoding: .utf8),
              !text.isEmpty else {
            return nil
        }
        return text
    }

    private func ensureLoadedFromDisk() {
        let alreadyLoaded = lock.withLock { loadedFromDisk }
        guard !alreadyLoaded else { return }
        var decodedMap: [String: AtomicCardBaseline] = [:]
        let maxFileBytes = max(4 * 1024 * 1024, maxBaselineBytes * 8)
        if let fileURL,
           let data = try? Data(contentsOf: fileURL),
           data.count <= maxFileBytes,
           let decoded = try? JSONDecoder().decode([String: AtomicCardBaseline].self, from: data) {
            decodedMap = decoded.filter { envID, entry in
                !envID.isEmpty
                    && !entry.rawCardJSONs.isEmpty
                    && LiveGoatCoreClientProjections.parseJSONObject(entry.cursorJSON) != nil
            }
        }
        lock.withLock {
            guard !loadedFromDisk else { return }
            loadedFromDisk = true
            for (envID, baseline) in decodedMap where baselinesByEnv[envID] == nil {
                baselinesByEnv[envID] = baseline
            }
        }
    }

    /// MUST be called while holding `lock`: enqueues on serial `ioQueue` in strict lock acquisition
    /// order with a monotonic generation guard so out-of-order writes can NEVER resurrect cleared data.
    private func schedulePersistLocked() {
        guard let fileURL else { return }
        persistGeneration &+= 1
        let targetGen = persistGeneration
        ioQueue.async { [weak self] in
            guard let self else { return }
            let snapshot: [String: AtomicCardBaseline]? = self.lock.withLock {
                guard self.persistGeneration == targetGen else { return nil }
                return self.baselinesByEnv
            }
            guard let snapshot else { return }
            if snapshot.isEmpty {
                try? FileManager.default.removeItem(at: fileURL)
                return
            }
            let dir = fileURL.deletingLastPathComponent()
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            if let data = try? JSONEncoder().encode(snapshot) {
                try? data.write(to: fileURL, options: [.atomic])
            }
        }
    }

    private func scheduleRemoveAllLocked() {
        guard let fileURL else { return }
        persistGeneration &+= 1
        let targetGen = persistGeneration
        ioQueue.async { [weak self] in
            guard let self else { return }
            let stillCurrent = self.lock.withLock { self.persistGeneration == targetGen }
            guard stillCurrent else { return }
            try? FileManager.default.removeItem(at: fileURL)
        }
    }
}

extension LiveGoatCoreClient {
    /// Enforces `crates/goat2-host-ws/src/ws/connection/dispatch.rs:39`:
    /// `subscribe_cards` MUST NEVER combine `projectPage` with a non-empty `cursor` (`after`)
    /// or inline `after` / `options.known`.
    static func sanitizedSubscriptionParamsJSON(
        topic: String,
        paramsJSON: String?,
        cursor: String?
    ) -> String? {
        guard topic == "subscribe_cards",
              let paramsJSON,
              var obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON),
              obj["projectPage"] != nil else {
            return paramsJSON
        }
        let hasCursor = !(cursor?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
        let hasInlineAfter = obj["after"].map { !($0 is NSNull) } ?? false
        let hasInlineKnown = (obj["options"] as? [String: Any])?["known"].map { !($0 is NSNull) } ?? false
        guard hasCursor || hasInlineAfter || hasInlineKnown else {
            return paramsJSON
        }
        obj.removeValue(forKey: "projectPage")
        return obj.isEmpty ? nil : LiveGoatCoreClientProjections.encodeJSON(obj)
    }

    /// RN `shellMethod.ts:454-466` parity:
    /// - If `frames` already holds live cards in memory, reuse the in-memory cursor directly.
    /// - On cold start (empty `cardsByEnv`), ONLY send a persisted `after` cursor when an atomically
    ///   paired lossless raw `ThreadCard` baseline (`<= 512 KiB`) exists and restores cleanly through
    ///   `restoreAtomicCardBaseline` (preserving all lifecycles, projects, fold lineage, pins, previews,
    ///   and remote peer cards). Otherwise return `nil` so the host streams a fresh initial snapshot.
    func resolvedColdStartCardsCursor(for environmentID: String) -> String? {
        if frames.hasLiveCards(environmentID: environmentID) {
            return frames.cardCursorStore.cursor(for: environmentID)
        }
        guard let baseline = frames.cardCursorStore.coldStartBaseline(for: environmentID) else {
            return nil
        }
        let restored = frames.restoreAtomicCardBaseline(
            rawCardJSONs: baseline.rawCardJSONs,
            environmentID: environmentID,
            machineNameLookup: machineDisplayName(for:)
        )
        return restored ? baseline.cursorJSON : nil
    }
}
