import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Thread-safe Rust `ArtifactStoreHandle` bridge (`MIG-18` + `PAR-10`) owning per-environment
/// invalidation epochs, versioned text cache, live change reconciliation, turn-artifact projection,
/// and disk persistence into Rust `CacheShellHandle` (`shell-store.sqlite`, 7-day TTL).
public final class GoatArtifactRustStore: @unchecked Sendable {
    public static let shared = GoatArtifactRustStore()

    private let lock = NSLock()
    private var epochByEnv: [String: Int64] = [:]
    private var textCache: [String: String] = [:]
    private let persistentCache: ArtifactPersistentCache
    private weak var attachedShellCacheOwner: AnyObject?
    #if canImport(GoatClientCore)
    private let handle = GoatClientCore.ArtifactStoreHandle()
    #endif

    public init(persistentBackend: (any ArtifactKVStoreBackend)? = nil) {
        self.persistentCache = ArtifactPersistentCache(backend: persistentBackend ?? InMemoryArtifactKVBackend())
    }

    public func attachPersistentBackend(_ backend: any ArtifactKVStoreBackend, owner: AnyObject? = nil) {
        let shouldReplace: Bool = lock.withLock {
            if let owner, attachedShellCacheOwner === owner { return false }
            attachedShellCacheOwner = owner
            return true
        }
        guard shouldReplace else { return }
        persistentCache.replaceBackend(backend)
    }

    public func epoch(for environmentID: String) -> Int64 {
        let local = lock.withLock { epochByEnv[environmentID] ?? 0 }
        #if canImport(GoatClientCore)
        if let e = try? handle.epochForEnvironment(environmentId: environmentID) {
            return max(e, local)
        }
        #endif
        return local
    }

    @discardableResult
    public func applyListSnapshot(
        environmentID: String,
        records: [ArtifactRecord],
        complete: Bool,
        nowMs: Int64
    ) -> Int64 {
        persistentCache.writeList(environmentID: environmentID, records: records, complete: complete, nowMs: nowMs)
        var rustEpoch: Int64?
        #if canImport(GoatClientCore)
        let payload = records.map(Self.wireRecordDict)
        if let data = try? JSONSerialization.data(withJSONObject: payload),
           let json = String(data: data, encoding: .utf8),
           let env = try? handle.applyListSnapshotJson(
               environmentId: environmentID, recordsJson: json, complete: complete, nowMs: nowMs
           ) {
            rustEpoch = env.epoch
        }
        #endif
        return bumpEpoch(for: environmentID, floor: rustEpoch)
    }

    public func applyDetailModel(environmentID: String, detail: ArtifactDetail, nowMs: Int64) {
        persistentCache.writeDetail(environmentID: environmentID, detail: detail, nowMs: nowMs)
    }

    @discardableResult
    public func upsertCachedRecord(environmentID: String, record: ArtifactRecord, nowMs: Int64) -> Int64 {
        persistentCache.upsertRecord(environmentID: environmentID, record: record, nowMs: nowMs)
        return bumpEpoch(for: environmentID, floor: nil)
    }

    @discardableResult
    public func applyDetailSnapshot(environmentID: String, rawDetailJSON: String, nowMs: Int64) -> Int64 {
        var rustEpoch: Int64?
        #if canImport(GoatClientCore)
        if let env = try? handle.applyDetailSnapshotJson(
            environmentId: environmentID, detailJson: rawDetailJSON, nowMs: nowMs
        ) {
            rustEpoch = env.epoch
        }
        #endif
        return bumpEpoch(for: environmentID, floor: rustEpoch)
    }

    @discardableResult
    public func applyChangedEvent(environmentID: String, rawEventJSON: String, nowMs: Int64) -> Int64 {
        var rustEpoch: Int64?
        #if canImport(GoatClientCore)
        if let env = try? handle.applyArtifactChangedEvent(
            environmentId: environmentID, eventJson: rawEventJSON, nowMs: nowMs
        ) {
            rustEpoch = env.epoch
        }
        #endif
        return bumpEpoch(for: environmentID, floor: rustEpoch)
    }

    @discardableResult
    public func bumpInMemoryEpoch(for environmentID: String) -> Int64 {
        bumpEpoch(for: environmentID, floor: nil)
    }

    private func bumpEpoch(for environmentID: String, floor: Int64?) -> Int64 {
        lock.withLock {
            let next = max((epochByEnv[environmentID] ?? 0) + 1, floor ?? 0)
            epochByEnv[environmentID] = next
            return next
        }
    }

    @discardableResult
    public func putText(
        environmentID: String,
        artifactID: String,
        versionID: String,
        contentSha256: String,
        text: String,
        nowMs: Int64
    ) -> Bool {
        _ = persistentCache.writeText(
            environmentID: environmentID,
            artifactID: artifactID,
            versionID: versionID,
            contentSha256: contentSha256,
            text: text,
            nowMs: nowMs
        )
        #if canImport(GoatClientCore)
        if let ok = try? handle.putText(
            environmentId: environmentID, artifactId: artifactID, versionId: versionID,
            contentSha256: contentSha256, text: text, nowMs: nowMs
        ) {
            return ok
        }
        #endif
        let key = "\(environmentID)\u{0}\(artifactID)\u{0}\(versionID)\u{0}\(contentSha256)"
        lock.withLock { textCache[key] = text }
        return true
    }

    public func cachedText(
        environmentID: String,
        artifactID: String,
        versionID: String,
        contentSha256: String
    ) -> String? {
        #if canImport(GoatClientCore)
        if let env = try? handle.getTextEnvelope(
            environmentId: environmentID, artifactId: artifactID,
            versionId: versionID, contentSha256: contentSha256
        ), let data = env.payloadJson.data(using: .utf8),
           let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let text = obj["text"] as? String {
            return text
        }
        #endif
        let key = "\(environmentID)\u{0}\(artifactID)\u{0}\(versionID)\u{0}\(contentSha256)"
        if let inMem = lock.withLock({ textCache[key] }) {
            return inMem
        }
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        if let persisted = persistentCache.readText(
            environmentID: environmentID,
            artifactID: artifactID,
            versionID: versionID,
            contentSha256: contentSha256,
            nowMs: nowMs
        ) {
            lock.withLock { textCache[key] = persisted.value }
            #if canImport(GoatClientCore)
            _ = try? handle.putText(
                environmentId: environmentID,
                artifactId: artifactID,
                versionId: versionID,
                contentSha256: contentSha256,
                text: persisted.value,
                nowMs: persisted.savedAtMs
            )
            #endif
            return persisted.value
        }
        return nil
    }

    public func cachedList(
        environmentID: String,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> (records: [ArtifactRecord], savedAt: Date)? {
        guard let cached = persistentCache.readList(environmentID: environmentID, nowMs: nowMs) else { return nil }
        return (cached.value, cached.savedAt)
    }

    public func cachedDetail(
        environmentID: String,
        artifactID: String,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> (detail: ArtifactDetail, savedAt: Date)? {
        guard let cached = persistentCache.readDetail(environmentID: environmentID, artifactID: artifactID, nowMs: nowMs) else {
            return nil
        }
        return (cached.value, cached.savedAt)
    }

    public func cachedRecord(
        environmentID: String,
        artifactID: String,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> ArtifactRecord? {
        persistentCache.readRecord(environmentID: environmentID, artifactID: artifactID, nowMs: nowMs)
    }

    public func cachedTextEntry(
        environmentID: String,
        artifactID: String,
        versionID: String,
        contentSha256: String,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> (text: String, savedAt: Date)? {
        guard let cached = persistentCache.readText(
            environmentID: environmentID,
            artifactID: artifactID,
            versionID: versionID,
            contentSha256: contentSha256,
            nowMs: nowMs
        ) else { return nil }
        return (cached.value, cached.savedAt)
    }

    public func cachedPinnedIDs(
        environmentID: String,
        records: [ArtifactRecord],
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> Set<String> {
        persistentCache.pinnedIDs(environmentID: environmentID, records: records, nowMs: nowMs)
    }

    @discardableResult
    public func removeArtifact(environmentID: String, artifactID: String) -> Int64 {
        persistentCache.remove(
            environmentID: environmentID,
            artifactID: artifactID,
            nowMs: Int64(Date().timeIntervalSince1970 * 1000)
        )
        var rustEpoch: Int64?
        #if canImport(GoatClientCore)
        if let epoch = try? handle.removeArtifact(environmentId: environmentID, artifactId: artifactID) {
            rustEpoch = epoch
        }
        #endif
        let prefix = "\(environmentID)\u{0}\(artifactID)\u{0}"
        return lock.withLock {
            textCache = textCache.filter { !$0.key.hasPrefix(prefix) }
            let next = max((epochByEnv[environmentID] ?? 0) + 1, rustEpoch ?? 0)
            epochByEnv[environmentID] = next
            return next
        }
    }

    @discardableResult
    public func clearEnvironment(environmentID: String) -> Int64 {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let listed = persistentCache.readList(environmentID: environmentID, nowMs: nowMs)?.value ?? []
        persistentCache.clear(environmentID: environmentID, nowMs: nowMs)
        var rustEpoch: Int64?
        #if canImport(GoatClientCore)
        for rec in listed {
            if let ep = try? handle.removeArtifact(environmentId: environmentID, artifactId: rec.artifactId) {
                rustEpoch = max(rustEpoch ?? 0, ep)
            }
        }
        if let env = try? handle.applyListSnapshotJson(
            environmentId: environmentID, recordsJson: "[]", complete: true, nowMs: nowMs
        ) {
            rustEpoch = max(rustEpoch ?? 0, env.epoch)
        }
        #else
        _ = listed
        #endif
        let envPrefix = "\(environmentID)\u{0}"
        return lock.withLock {
            textCache = textCache.filter { !$0.key.hasPrefix(envPrefix) }
            let next = max((epochByEnv[environmentID] ?? 0) + 1, rustEpoch ?? 0)
            epochByEnv[environmentID] = next
            return next
        }
    }

    public func projectTurnArtifactJSON(
        toolName: String,
        inputJSON: String,
        outputJSON: String,
        sourceItemID: String
    ) -> String? {
        #if canImport(GoatClientCore)
        return (try? handle.projectTurnArtifactEnvelope(
            toolName: toolName, inputJson: inputJSON, outputJson: outputJSON, sourceItemId: sourceItemID
        ))?.payloadJson
        #else
        _ = (toolName, inputJSON, outputJSON, sourceItemID)
        return nil
        #endif
    }

    #if canImport(GoatClientCore)
    private static func wireRecordDict(_ r: ArtifactRecord) -> [String: Any] {
        var d: [String: Any] = [
            "artifactId": r.artifactId,
            "title": r.title,
            "kind": r.kind,
            "latestVersion": r.latestVersion,
            "latestVersionId": r.latestVersionId,
            "createdAtMs": Int64(saturating: r.createdAt.timeIntervalSince1970 * 1000),
            "updatedAtMs": Int64(saturating: r.updatedAt.timeIntervalSince1970 * 1000),
            "starred": r.starred,
            "pinnedCount": r.pinnedCount ?? 0,
        ]
        if let vc = r.versionCount { d["versionCount"] = vc }
        return d
    }
    #endif
}
