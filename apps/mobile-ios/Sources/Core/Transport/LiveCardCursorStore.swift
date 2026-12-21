import Foundation

/// RN-parity `CardCursor` persistence & reconciliation store (`packages/goat2-client/src/cardSync.ts`):
/// - Tracks each environment's latest `cards_caught_up` structured cursor (`{ epoch, cardSeq, remotes? }`).
/// - Applies `delta: true` merges by `nodeId` (sorted ascending) and machine-scoped `cards_reset` remote pruning.
/// - Clears cleanly on full `cards_reset`, machine removal, or 4401 revocation.
/// - Persists atomically to disk when file-backed so cold restarts with a local card baseline resume via
///   `subscribe_cards(after: <cursor>)` without re-streaming thousands of cards.
public final class LiveCardCursorStore: @unchecked Sendable {
    private let fileURL: URL?
    private let lock = NSLock()
    private let ioQueue = DispatchQueue(label: "si.goat.native.card-cursor-store", qos: .utility)
    private var cursorsByEnv: [String: String] = [:]
    private var loadedFromDisk = false

    public init(fileURL: URL?) {
        self.fileURL = fileURL
    }

    public static func inMemory() -> LiveCardCursorStore {
        LiveCardCursorStore(fileURL: nil)
    }

    public static func liveDefault(bundleIdentifier: String) -> LiveCardCursorStore {
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        let safeBundle = bundleIdentifier.isEmpty ? "si.goat.mobile" : bundleIdentifier
        let url = base
            .appendingPathComponent("goat-hot-shell-\(safeBundle)", isDirectory: true)
            .appendingPathComponent("card-cursors-v1.json")
        return LiveCardCursorStore(fileURL: url)
    }

    func cursor(for environmentID: String) -> String? {
        ensureLoadedFromDisk()
        return lock.withLock { cursorsByEnv[environmentID] }
    }

    @discardableResult
    func recordCaughtUp(
        environmentID: String,
        cursorObject: [String: Any],
        isDelta: Bool
    ) -> String? {
        ensureLoadedFromDisk()
        let (merged, snapshotToPersist): (String?, [String: String]?) = lock.withLock {
            let previous = cursorsByEnv[environmentID]
            guard let next = Self.applyCaughtUp(
                heldJSON: previous,
                incomingCursor: cursorObject,
                isDelta: isDelta
            ) else {
                return (nil, nil)
            }
            guard previous != next else { return (next, nil) }
            cursorsByEnv[environmentID] = next
            return (next, cursorsByEnv)
        }
        if let snapshotToPersist {
            persistAsync(snapshotToPersist)
        }
        return merged
    }

    @discardableResult
    func removeRemote(environmentID: String, remoteNodeID: String) -> String? {
        ensureLoadedFromDisk()
        let (updated, snapshotToPersist): (String?, [String: String]?) = lock.withLock {
            guard let previous = cursorsByEnv[environmentID] else { return (nil, nil) }
            let next = Self.removingRemote(from: previous, nodeID: remoteNodeID)
            guard next != previous else { return (next, nil) }
            if let next {
                cursorsByEnv[environmentID] = next
            } else {
                cursorsByEnv.removeValue(forKey: environmentID)
            }
            return (next, cursorsByEnv)
        }
        if let snapshotToPersist {
            persistAsync(snapshotToPersist)
        }
        return updated
    }

    func clear(environmentID: String) {
        ensureLoadedFromDisk()
        let snapshotToPersist: [String: String]? = lock.withLock {
            guard cursorsByEnv.removeValue(forKey: environmentID) != nil else { return nil }
            return cursorsByEnv
        }
        if let snapshotToPersist {
            persistAsync(snapshotToPersist)
        }
    }

    func clearAll() {
        let hadEntries = lock.withLock { () -> Bool in
            loadedFromDisk = true
            let nonEmpty = !cursorsByEnv.isEmpty
            cursorsByEnv.removeAll()
            return nonEmpty
        }
        if hadEntries, let fileURL {
            ioQueue.async {
                try? FileManager.default.removeItem(at: fileURL)
            }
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
              incomingCursor["cardSeq"] != nil else {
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
        var decodedMap: [String: String] = [:]
        if let fileURL,
           let data = try? Data(contentsOf: fileURL),
           data.count <= 256 * 1024,
           let decoded = try? JSONDecoder().decode([String: String].self, from: data) {
            decodedMap = decoded.filter { !$0.key.isEmpty && LiveGoatCoreClientProjections.parseJSONObject($0.value) != nil }
        }
        lock.withLock {
            guard !loadedFromDisk else { return }
            loadedFromDisk = true
            for (envID, cursorJSON) in decodedMap where cursorsByEnv[envID] == nil {
                cursorsByEnv[envID] = cursorJSON
            }
        }
    }

    private func persistAsync(_ snapshot: [String: String]) {
        guard let fileURL else { return }
        ioQueue.async {
            let dir = fileURL.deletingLastPathComponent()
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            if let data = try? JSONEncoder().encode(snapshot) {
                try? data.write(to: fileURL, options: [.atomic])
            }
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

    /// RN `shellMethod.ts:461-466` parity: only resume with a persisted cold-start `after` cursor
    /// when a matching local card baseline is present (hydrating `frames.cardsByEnv` from SQLite if
    /// needed so a 0-delta `cards_caught_up` never blanks out the host's cards).
    func resolvedColdStartCardsCursor(for environmentID: String) -> String? {
        guard let persisted = frames.cardCursorStore.cursor(for: environmentID), !persisted.isEmpty else {
            return nil
        }
        if frames.hasLiveCards(environmentID: environmentID) {
            return persisted
        }
        let baseline = (try? bridge.queryShellCards(environmentID: environmentID, limit: 200)) ?? []
        guard !baseline.isEmpty else { return nil }
        frames.seedBaselineCardsIfEmpty(
            baseline,
            environmentID: environmentID,
            machineNameLookup: machineDisplayName(for:)
        )
        return frames.hasLiveCards(environmentID: environmentID) ? persisted : nil
    }
}
