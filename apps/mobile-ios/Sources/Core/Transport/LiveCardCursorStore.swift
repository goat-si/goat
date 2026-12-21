import Foundation

/// Card sync cursor store delegating unbounded persistence to Rust R-18A SQLite cursor KV
/// (`NativeCardSyncCursorBridge`: `get_card_sync_cursor` / `set_card_sync_cursor` / `clear_card_sync_cursor`,
/// eliminating the legacy 512 KiB flat-file cap on real hubs), while retaining a compact atomic
/// file/memory baseline fallback for standalone SwiftPM tests without `GoatClientCore`.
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
    private var rustCursorBridge: (any NativeCardSyncCursorBridge)?
    private var cursorsByEnv: [String: String] = [:]
    private var baselinesByEnv: [String: AtomicCardBaseline] = [:]
    private var loadedFromDisk = false
    private var persistGeneration: UInt64 = 0

    public init(
        fileURL: URL?,
        maxBaselineBytes: Int = LiveCardCursorStore.maxBaselineBytes,
        rustCursorBridge: (any NativeCardSyncCursorBridge)? = nil
    ) {
        self.fileURL = fileURL
        self.maxBaselineBytes = max(1024, maxBaselineBytes)
        self.rustCursorBridge = rustCursorBridge
    }

    public static func inMemory(
        maxBaselineBytes: Int = LiveCardCursorStore.maxBaselineBytes,
        rustCursorBridge: (any NativeCardSyncCursorBridge)? = nil
    ) -> LiveCardCursorStore {
        LiveCardCursorStore(fileURL: nil, maxBaselineBytes: maxBaselineBytes, rustCursorBridge: rustCursorBridge)
    }

    public static func liveDefault(bundleIdentifier: String) -> LiveCardCursorStore {
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        let safeBundle = bundleIdentifier.isEmpty ? "si.goat.mobile" : bundleIdentifier
        return LiveCardCursorStore(
            fileURL: base.appendingPathComponent("goat-hot-shell-\(safeBundle)", isDirectory: true)
                .appendingPathComponent("card-cursors-v2.json")
        )
    }

    /// Attaches R-18A Rust SQLite cursor KV bridge (unbounded, causally ordered after v3 `shell_cards`).
    func attachRustCursorBridge(_ bridge: (any NativeCardSyncCursorBridge)?) {
        lock.withLock { rustCursorBridge = bridge }
    }

    var hasRustCursorBridge: Bool { lock.withLock { rustCursorBridge != nil } }

    func cursor(for environmentID: String) -> String? {
        if let rust = lock.withLock({ rustCursorBridge }) {
            if let mem = lock.withLock({ cursorsByEnv[environmentID] }) { return mem }
            if let persisted = try? rust.getCardSyncCursor(environmentID: environmentID), !persisted.isEmpty {
                lock.withLock { cursorsByEnv[environmentID] = persisted }
                return persisted
            }
        }
        ensureLoadedFromDisk()
        return lock.withLock { cursorsByEnv[environmentID] ?? baselinesByEnv[environmentID]?.cursorJSON }
    }

    func coldStartBaseline(for environmentID: String) -> AtomicCardBaseline? {
        ensureLoadedFromDisk()
        return lock.withLock {
            guard let b = baselinesByEnv[environmentID], !b.cursorJSON.isEmpty, !b.rawCardJSONs.isEmpty else { return nil }
            return b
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
        let (next, rust) = lock.withLock { () -> (String?, (any NativeCardSyncCursorBridge)?) in
            let prev = cursorsByEnv[environmentID] ?? baselinesByEnv[environmentID]?.cursorJSON
            guard let next = Self.applyCaughtUp(heldJSON: prev, incomingCursor: cursorObject, isDelta: isDelta) else {
                return (nil, nil)
            }
            cursorsByEnv[environmentID] = next
            updateBaselineLocked(environmentID: environmentID, cursor: next, rawCards: rawCardsForAtomicBaseline)
            return (next, rustCursorBridge)
        }
        if let next, let rust {
            do { try rust.setCardSyncCursor(environmentID: environmentID, cursor: next) }
            catch { GoatCoreLog.warning("R-18A setCardSyncCursor failed env=\(environmentID): \(error)") }
        }
        return next
    }

    @discardableResult
    func removeRemote(environmentID: String, remoteNodeID: String, remainingRawCards: [String]? = nil) -> String? {
        ensureLoadedFromDisk()
        let (next, rust) = lock.withLock { () -> (String?, (any NativeCardSyncCursorBridge)?) in
            guard let prev = cursorsByEnv[environmentID] ?? baselinesByEnv[environmentID]?.cursorJSON else { return (nil, nil) }
            let next = Self.removingRemote(from: prev, nodeID: remoteNodeID)
            if let next { cursorsByEnv[environmentID] = next } else { cursorsByEnv.removeValue(forKey: environmentID) }
            updateBaselineLocked(environmentID: environmentID, cursor: next, rawCards: remainingRawCards)
            return (next, rustCursorBridge)
        }
        if let rust {
            do {
                if let next { try rust.setCardSyncCursor(environmentID: environmentID, cursor: next) }
                else { try rust.clearCardSyncCursor(environmentID: environmentID) }
            } catch {
                GoatCoreLog.warning("R-18A removeRemote cursor sync failed env=\(environmentID): \(error)")
            }
        }
        return next
    }

    func clear(environmentID: String) {
        ensureLoadedFromDisk()
        let rust = lock.withLock { () -> (any NativeCardSyncCursorBridge)? in
            cursorsByEnv.removeValue(forKey: environmentID)
            if baselinesByEnv.removeValue(forKey: environmentID) != nil { schedulePersistLocked() }
            return rustCursorBridge
        }
        if let rust {
            do { try rust.clearCardSyncCursor(environmentID: environmentID) }
            catch { GoatCoreLog.warning("R-18A clearCardSyncCursor failed env=\(environmentID): \(error)") }
        }
    }

    func clearAll() {
        let (envs, rust) = lock.withLock { () -> ([String], (any NativeCardSyncCursorBridge)?) in
            loadedFromDisk = true
            let keys = Array(Set(cursorsByEnv.keys).union(baselinesByEnv.keys))
            cursorsByEnv.removeAll()
            let had = !baselinesByEnv.isEmpty
            baselinesByEnv.removeAll()
            if had || fileURL != nil { schedulePersistLocked(forceRemove: true) }
            return (keys, rustCursorBridge)
        }
        if let rust {
            for envID in envs { _ = try? rust.clearCardSyncCursor(environmentID: envID) }
        }
    }

    func waitUntilPersistedForTesting() async {
        await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in ioQueue.async { c.resume() } }
    }

    static func applyCaughtUp(heldJSON: String?, incomingCursor: [String: Any], isDelta: Bool) -> String? {
        guard let epoch = (incomingCursor["epoch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !epoch.isEmpty,
              LiveGoatCoreClientProjections.uint64Value(incomingCursor["cardSeq"]) != nil else { return nil }
        guard isDelta else { return encodeNormalizedCursor(incomingCursor) }
        var byNode: [String: [String: Any]] = [:]
        for list in [heldJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)?["remotes"], incomingCursor["remotes"]] {
            for r in (list as? [[String: Any]]) ?? [] {
                if let id = r["nodeId"] as? String, !id.isEmpty { byNode[id] = r }
            }
        }
        var merged = incomingCursor
        if !byNode.isEmpty { merged["remotes"] = byNode.keys.sorted().compactMap { byNode[$0] } }
        else { merged.removeValue(forKey: "remotes") }
        return encodeNormalizedCursor(merged)
    }

    static func removingRemote(from heldJSON: String?, nodeID: String) -> String? {
        guard let heldJSON, !nodeID.isEmpty,
              var obj = LiveGoatCoreClientProjections.parseJSONObject(heldJSON),
              let remotes = obj["remotes"] as? [[String: Any]],
              remotes.contains(where: { ($0["nodeId"] as? String) == nodeID }) else { return heldJSON }
        let filtered = remotes.filter { ($0["nodeId"] as? String) != nodeID }
        if filtered.isEmpty { obj.removeValue(forKey: "remotes") } else { obj["remotes"] = filtered }
        return encodeNormalizedCursor(obj)
    }

    private static func encodeNormalizedCursor(_ cursorObject: [String: Any]) -> String? {
        guard JSONSerialization.isValidJSONObject(cursorObject),
              let data = try? JSONSerialization.data(withJSONObject: cursorObject, options: [.sortedKeys]),
              let text = String(data: data, encoding: .utf8), !text.isEmpty else { return nil }
        return text
    }

    private func updateBaselineLocked(environmentID: String, cursor: String?, rawCards: [String]?) {
        guard rustCursorBridge == nil else {
            if baselinesByEnv.removeValue(forKey: environmentID) != nil { schedulePersistLocked() }
            return
        }
        let next: AtomicCardBaseline?
        if let cursor, let rawCards, !rawCards.isEmpty,
           rawCards.reduce(cursor.utf8.count, { $0 + $1.utf8.count }) <= maxBaselineBytes {
            next = AtomicCardBaseline(cursorJSON: cursor, rawCardJSONs: rawCards)
        } else {
            next = nil
        }
        guard baselinesByEnv[environmentID] != next else { return }
        if let next { baselinesByEnv[environmentID] = next } else { baselinesByEnv.removeValue(forKey: environmentID) }
        schedulePersistLocked()
    }

    private func ensureLoadedFromDisk() {
        guard !lock.withLock({ loadedFromDisk }) else { return }
        var decodedMap: [String: AtomicCardBaseline] = [:]
        if let fileURL, let data = try? Data(contentsOf: fileURL),
           data.count <= max(4 * 1024 * 1024, maxBaselineBytes * 8),
           let decoded = try? JSONDecoder().decode([String: AtomicCardBaseline].self, from: data) {
            decodedMap = decoded.filter { !$0.key.isEmpty && !$0.value.rawCardJSONs.isEmpty && LiveGoatCoreClientProjections.parseJSONObject($0.value.cursorJSON) != nil }
        }
        lock.withLock {
            guard !loadedFromDisk else { return }
            loadedFromDisk = true
            for (k, v) in decodedMap where baselinesByEnv[k] == nil { baselinesByEnv[k] = v }
        }
    }

    private func schedulePersistLocked(forceRemove: Bool = false) {
        guard let fileURL else { return }
        persistGeneration &+= 1
        let gen = persistGeneration
        ioQueue.async { [weak self] in
            guard let self else { return }
            let snap: [String: AtomicCardBaseline]? = self.lock.withLock {
                self.persistGeneration == gen ? self.baselinesByEnv : nil
            }
            guard let snap else { return }
            if forceRemove || snap.isEmpty { try? FileManager.default.removeItem(at: fileURL); return }
            try? FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            if let data = try? JSONEncoder().encode(snap) { try? data.write(to: fileURL, options: [.atomic]) }
        }
    }
}

extension LiveGoatCoreClient {
    /// Enforces `crates/goat2-host-ws/src/ws/connection/dispatch.rs:39`:
    /// `subscribe_cards` MUST NEVER combine `projectPage` with a non-empty `cursor`/`after`/`options.known`.
    static func sanitizedSubscriptionParamsJSON(topic: String, paramsJSON: String?, cursor: String?) -> String? {
        guard topic == "subscribe_cards",
              let paramsJSON,
              var obj = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON),
              obj["projectPage"] != nil else { return paramsJSON }
        let hasCursor = !(cursor?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
        let hasInlineAfter = obj["after"].map { !($0 is NSNull) } ?? false
        let hasInlineKnown = (obj["options"] as? [String: Any])?["known"].map { !($0 is NSNull) } ?? false
        guard hasCursor || hasInlineAfter || hasInlineKnown else { return paramsJSON }
        obj.removeValue(forKey: "projectPage")
        return obj.isEmpty ? nil : LiveGoatCoreClientProjections.encodeJSON(obj)
    }

    /// Resolves the `after` cursor for `subscribe_cards`:
    /// 1. Live in-memory cards -> reuse cursor directly.
    /// 2. R-18A unbounded SQLite cursor KV (`NativeCardSyncCursorBridge`) -> resume directly (no 512 KiB cap,
    ///    cards already hydrated on cold start via Rust v3 `shell_store` + `CardIndexes`).
    /// 3. Standalone SwiftPM fallback -> lossless atomic baseline restore (`<= 512 KiB`).
    func resolvedColdStartCardsCursor(for environmentID: String) -> String? {
        if let rustCursor = bridge as? any NativeCardSyncCursorBridge, !frames.cardCursorStore.hasRustCursorBridge {
            frames.cardCursorStore.attachRustCursorBridge(rustCursor)
        }
        if frames.hasLiveCards(environmentID: environmentID) {
            return frames.cardCursorStore.cursor(for: environmentID)
        }
        if frames.cardCursorStore.hasRustCursorBridge,
           let unboundedCursor = frames.cardCursorStore.cursor(for: environmentID) {
            return unboundedCursor
        }
        guard let baseline = frames.cardCursorStore.coldStartBaseline(for: environmentID) else { return nil }
        return frames.restoreAtomicCardBaseline(
            rawCardJSONs: baseline.rawCardJSONs,
            environmentID: environmentID,
            machineNameLookup: machineDisplayName(for:)
        ) ? baseline.cursorJSON : nil
    }
}
