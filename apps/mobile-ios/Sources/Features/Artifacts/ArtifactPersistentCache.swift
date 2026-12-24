import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Synchronous key-value seam backing `ArtifactPersistentCache`.
/// Production attaches `RustCacheShellArtifactKVBackend` (Rust `CacheShellHandle` -> `shell-store.sqlite`);
/// headless SPM tests inject `InMemoryArtifactKVBackend` to simulate cold restarts and TTL expiration.
public protocol ArtifactKVStoreBackend: AnyObject, Sendable {
    func getString(namespace: String, key: String, nowMs: Int64) -> String?
    func setString(namespace: String, key: String, value: String, expiresAtMs: Int64, nowMs: Int64)
    func deleteKey(namespace: String, key: String)
}

/// Thread-safe in-memory KV backend honoring `expiresAtMs` for deterministic cold-restart & TTL tests.
public final class InMemoryArtifactKVBackend: ArtifactKVStoreBackend, @unchecked Sendable {
    private struct Entry {
        let value: String
        let expiresAtMs: Int64
    }

    private let lock = NSLock()
    private var storage: [String: Entry] = [:]

    public init() {}

    private func compositeKey(namespace: String, key: String) -> String {
        "\(namespace)\u{0000}\(key)"
    }

    public func getString(namespace: String, key: String, nowMs: Int64) -> String? {
        lock.withLock {
            let ck = compositeKey(namespace: namespace, key: key)
            guard let entry = storage[ck] else { return nil }
            if entry.expiresAtMs <= nowMs {
                storage.removeValue(forKey: ck)
                return nil
            }
            return entry.value
        }
    }

    public func setString(namespace: String, key: String, value: String, expiresAtMs: Int64, nowMs: Int64) {
        _ = nowMs
        lock.withLock {
            storage[compositeKey(namespace: namespace, key: key)] = Entry(value: value, expiresAtMs: expiresAtMs)
        }
    }

    public func deleteKey(namespace: String, key: String) {
        lock.withLock {
            _ = storage.removeValue(forKey: compositeKey(namespace: namespace, key: key))
        }
    }
}

#if canImport(GoatClientCore)
/// Production `0xdead10cc`-safe KV backend persisting offline artifacts into Rust `CacheShellHandle`
/// (`shell-store.sqlite`, volatile durability with 7-day TTL).
public final class RustCacheShellArtifactKVBackend: ArtifactKVStoreBackend, @unchecked Sendable {
    private let shellCache: CacheShellHandle

    public init(shellCache: CacheShellHandle) {
        self.shellCache = shellCache
    }

    public func getString(namespace: String, key: String, nowMs: Int64) -> String? {
        try? shellCache.kvGet(
            generation: shellCache.generation(),
            class: .required,
            namespace: namespace,
            key: key,
            nowMs: nowMs
        )?.value
    }

    public func setString(namespace: String, key: String, value: String, expiresAtMs: Int64, nowMs: Int64) {
        let write = FfiKvWrite(
            namespace: namespace,
            key: key,
            value: value,
            durability: .volatile,
            expiresAtMs: expiresAtMs,
            updatedAtMs: nowMs
        )
        _ = try? shellCache.kvSet(
            generation: shellCache.generation(),
            class: .optional,
            write: write
        )
    }

    public func deleteKey(namespace: String, key: String) {
        _ = try? shellCache.kvDelete(
            generation: shellCache.generation(),
            class: .optional,
            namespace: namespace,
            key: key
        )
    }
}
#endif

/// Disk-backed offline artifact cache matching RN `apps/mobile/src/features/artifacts/artifactsCache.ts`:
/// - Stored in Rust `CacheShellHandle` KV (`shell-store.sqlite`, namespace `"artifacts"`, 7-day TTL).
/// - Bounds per environment: up to 32 details (LRU), up to 16 text blobs, each text `<= 1 MiB`,
///   and total stored text bytes per environment `<= 1 MiB`.
/// - Complete list snapshots prune cached details/texts for artifacts deleted on the host; truncated
///   incomplete lists preserve unlisted cached entries.
public final class ArtifactPersistentCache: @unchecked Sendable {
    public static let namespace = "artifacts"
    public static let keyPrefix = "artifacts:v1"
    public static let defaultTTLMs: Int64 = 7 * 24 * 60 * 60 * 1_000
    public static let maxDetailsPerEnv = 32
    public static let maxTextsPerEnv = 16
    /// The text itself. Stored as JSON it can be longer.
    public static let maxTextBytes = 1024 * 1024
    /// Longer values are refused by the store (`cache_shell`, 4 MiB).
    static let maxStoredBytes = 4 * 1024 * 1024
    /// What an entry of an index without sizes can hold at most. Such an index is older than the present limit.
    private static let unknownTextBytes = 512 * 1024
    public static let maxTotalTextBytesPerEnv = 1024 * 1024

    public struct CachedValue<T: Sendable>: Sendable {
        public let value: T
        public let savedAtMs: Int64

        public var savedAt: Date {
            Date(timeIntervalSince1970: Double(savedAtMs) / 1000.0)
        }
    }

    private struct StoredEnvelope<T: Codable>: Codable {
        let value: T
        let savedAtMs: Int64
    }

    private struct StoredArtifactRecord: Codable {
        let artifactId: String
        let title: String
        let kind: String
        let latestVersion: Int
        let latestVersionId: String
        let updatedAtMs: Double
        let createdAtMs: Double
        let starred: Bool
        let versionCount: Int?
        let pinnedCount: Int?

        init(from record: ArtifactRecord) {
            self.artifactId = record.artifactId
            self.title = record.title
            self.kind = record.kind
            self.latestVersion = record.latestVersion
            self.latestVersionId = record.latestVersionId
            self.updatedAtMs = record.updatedAt.timeIntervalSince1970 * 1000.0
            self.createdAtMs = record.createdAt.timeIntervalSince1970 * 1000.0
            self.starred = record.starred
            self.versionCount = record.versionCount
            self.pinnedCount = record.pinnedCount
        }

        func toModel() -> ArtifactRecord {
            ArtifactRecord(
                artifactId: artifactId,
                title: title,
                kind: kind,
                latestVersion: latestVersion,
                latestVersionId: latestVersionId,
                updatedAt: Date(timeIntervalSince1970: updatedAtMs / 1000.0),
                createdAt: Date(timeIntervalSince1970: createdAtMs / 1000.0),
                starred: starred,
                versionCount: versionCount,
                pinnedCount: pinnedCount
            )
        }
    }

    private struct StoredArtifactVersion: Codable {
        let artifactId: String
        let version: Int
        let versionId: String
        let contentSha256: String
        let rawBytes: Int
        let pinned: Bool
        let change: String
        let createdAtMs: Double

        init(from version: ArtifactVersionRecord) {
            self.artifactId = version.artifactId
            self.version = version.version
            self.versionId = version.versionId
            self.contentSha256 = version.contentSha256
            self.rawBytes = version.rawBytes
            self.pinned = version.pinned
            self.change = version.change
            self.createdAtMs = version.createdAt.timeIntervalSince1970 * 1000.0
        }

        func toModel() -> ArtifactVersionRecord {
            ArtifactVersionRecord(
                artifactId: artifactId,
                version: version,
                versionId: versionId,
                contentSha256: contentSha256,
                rawBytes: rawBytes,
                pinned: pinned,
                change: change,
                createdAt: Date(timeIntervalSince1970: createdAtMs / 1000.0)
            )
        }
    }

    private struct StoredArtifactDetail: Codable {
        let artifact: StoredArtifactRecord
        let versions: [StoredArtifactVersion]

        init(from detail: ArtifactDetail) {
            self.artifact = StoredArtifactRecord(from: detail.artifact)
            self.versions = detail.versions.map(StoredArtifactVersion.init(from:))
        }

        func toModel() -> ArtifactDetail {
            ArtifactDetail(artifact: artifact.toModel(), versions: versions.map { $0.toModel() })
        }
    }

    private struct TextIndex: Codable {
        let keys: [String]
        let sizes: [Int]?
    }

    private let lock = NSLock()
    private var backend: any ArtifactKVStoreBackend
    private let ttlMs: Int64

    public init(backend: any ArtifactKVStoreBackend, ttlMs: Int64 = ArtifactPersistentCache.defaultTTLMs) {
        self.backend = backend
        self.ttlMs = ttlMs
    }

    public func replaceBackend(_ newBackend: any ArtifactKVStoreBackend) {
        lock.withLock { backend = newBackend }
    }

    // MARK: - Key Builders

    private func baseKey(_ envID: String) -> String { "\(Self.keyPrefix):\(envID)" }
    private func listKey(_ envID: String) -> String { "\(baseKey(envID)):list" }
    private func detailsIndexKey(_ envID: String) -> String { "\(baseKey(envID)):details" }
    private func detailKey(_ envID: String, _ artifactID: String) -> String { "\(baseKey(envID)):detail:\(artifactID)" }
    private func textIndexKey(_ envID: String) -> String { "\(baseKey(envID)):text-index" }
    private func textKey(_ envID: String, _ artifactID: String, _ versionID: String, _ sha: String) -> String {
        "\(baseKey(envID)):text:\(artifactID):\(versionID):\(sha)"
    }

    private func textKeyArtifactID(_ key: String, envID: String) -> String? {
        let prefix = "\(baseKey(envID)):text:"
        guard key.hasPrefix(prefix) else { return nil }
        guard let shaColon = key.lastIndex(of: ":"), shaColon > prefix.endIndex else { return nil }
        let beforeSha = key[..<shaColon]
        guard let verColon = beforeSha.lastIndex(of: ":"), verColon >= prefix.endIndex else { return nil }
        return String(beforeSha[prefix.endIndex..<verColon])
    }

    // MARK: - Read / Write API

    public func readList(environmentID: String, nowMs: Int64) -> CachedValue<[ArtifactRecord]>? {
        lock.withLock { readListLocked(environmentID: environmentID, nowMs: nowMs) }
    }

    public func writeList(
        environmentID: String,
        records: [ArtifactRecord],
        complete: Bool,
        nowMs: Int64
    ) {
        lock.withLock {
            let listedIDs = Set(records.map(\.artifactId))
            let previous = readListLocked(environmentID: environmentID, nowMs: nowMs)?.value ?? []
            let unlisted = previous.filter { !listedIDs.contains($0.artifactId) }
            let stored = complete ? records : (records + unlisted)
            let env = StoredEnvelope(value: stored.map(StoredArtifactRecord.init(from:)), savedAtMs: nowMs)
            writeCodableLocked(env, key: listKey(environmentID), nowMs: nowMs)

            guard complete else { return }
            var detailsIdx = readCodableLocked([String].self, key: detailsIndexKey(environmentID), nowMs: nowMs) ?? []
            var gone = Set(unlisted.map(\.artifactId))
            for id in detailsIdx where !listedIDs.contains(id) {
                gone.insert(id)
            }
            let textEntries = readTextIndexLocked(environmentID: environmentID, nowMs: nowMs)
            for entry in textEntries {
                if let artID = textKeyArtifactID(entry.key, envID: environmentID), !listedIDs.contains(artID) {
                    gone.insert(artID)
                }
            }
            guard !gone.isEmpty else { return }
            let detailsBefore = detailsIdx.count
            detailsIdx.removeAll { gone.contains($0) }
            for id in gone {
                backend.deleteKey(namespace: Self.namespace, key: detailKey(environmentID, id))
            }
            if detailsIdx.count != detailsBefore {
                writeCodableLocked(detailsIdx, key: detailsIndexKey(environmentID), nowMs: nowMs)
            }
            let kept = textEntries.filter { entry in
                guard let artID = textKeyArtifactID(entry.key, envID: environmentID), gone.contains(artID) else {
                    return true
                }
                backend.deleteKey(namespace: Self.namespace, key: entry.key)
                return false
            }
            if kept.count != textEntries.count {
                writeTextIndexLocked(kept, environmentID: environmentID, nowMs: nowMs)
            }
        }
    }

    public func upsertRecord(environmentID: String, record: ArtifactRecord, nowMs: Int64) {
        lock.withLock {
            var list = readListLocked(environmentID: environmentID, nowMs: nowMs)?.value ?? []
            if let idx = list.firstIndex(where: { $0.artifactId == record.artifactId }) {
                list[idx] = record
            } else {
                list.insert(record, at: 0)
            }
            let env = StoredEnvelope(value: list.map(StoredArtifactRecord.init(from:)), savedAtMs: nowMs)
            writeCodableLocked(env, key: listKey(environmentID), nowMs: nowMs)
        }
    }

    public func readRecord(environmentID: String, artifactID: String, nowMs: Int64) -> ArtifactRecord? {
        lock.withLock {
            if let detail = readDetailLocked(environmentID: environmentID, artifactID: artifactID, nowMs: nowMs) {
                return detail.value.artifact
            }
            return readListLocked(environmentID: environmentID, nowMs: nowMs)?
                .value
                .first(where: { $0.artifactId == artifactID })
        }
    }

    public func readDetail(environmentID: String, artifactID: String, nowMs: Int64) -> CachedValue<ArtifactDetail>? {
        lock.withLock { readDetailLocked(environmentID: environmentID, artifactID: artifactID, nowMs: nowMs) }
    }

    public func writeDetail(environmentID: String, detail: ArtifactDetail, nowMs: Int64) {
        lock.withLock {
            let id = detail.artifact.artifactId
            let known = readCodableLocked([String].self, key: detailsIndexKey(environmentID), nowMs: nowMs) ?? []
            var keys = known.filter { $0 != id }
            keys.append(id)
            let evictCount = max(0, keys.count - Self.maxDetailsPerEnv)
            if evictCount > 0 {
                for oldID in keys.prefix(evictCount) {
                    backend.deleteKey(namespace: Self.namespace, key: detailKey(environmentID, oldID))
                }
            }
            let kept = Array(keys.dropFirst(evictCount))
            // Always refresh index TTL alongside the newly written detail.
            writeCodableLocked(kept, key: detailsIndexKey(environmentID), nowMs: nowMs)
            let env = StoredEnvelope(value: StoredArtifactDetail(from: detail), savedAtMs: nowMs)
            writeCodableLocked(env, key: detailKey(environmentID, id), nowMs: nowMs)
        }
    }

    public func readText(
        environmentID: String,
        artifactID: String,
        versionID: String,
        contentSha256: String,
        nowMs: Int64
    ) -> CachedValue<String>? {
        lock.withLock {
            let key = textKey(environmentID, artifactID, versionID, contentSha256)
            guard let env = readCodableLocked(StoredEnvelope<String>.self, key: key, nowMs: nowMs) else {
                return nil
            }
            return CachedValue(value: env.value, savedAtMs: env.savedAtMs)
        }
    }

    @discardableResult
    public func writeText(
        environmentID: String,
        artifactID: String,
        versionID: String,
        contentSha256: String,
        text: String,
        nowMs: Int64
    ) -> Bool {
        guard text.utf8.count <= Self.maxTextBytes else { return false }
        let env = StoredEnvelope(value: text, savedAtMs: nowMs)
        guard let data = try? JSONEncoder().encode(env),
              data.count <= Self.maxStoredBytes,
              let storedJSON = String(data: data, encoding: .utf8) else {
            return false
        }
        // The caps count the text, so one of the full size fits the total.
        let storedBytes = text.utf8.count
        return lock.withLock {
            let key = textKey(environmentID, artifactID, versionID, contentSha256)
            var entries = readTextIndexLocked(environmentID: environmentID, nowMs: nowMs).filter { $0.key != key }
            entries.append((key: key, size: storedBytes))
            var total = entries.reduce(0) { $0 + $1.size }
            var drop = 0
            while drop < entries.count - 1 && (entries.count - drop > Self.maxTextsPerEnv || total > Self.maxTotalTextBytesPerEnv) {
                backend.deleteKey(namespace: Self.namespace, key: entries[drop].key)
                total -= entries[drop].size
                drop += 1
            }
            let kept = Array(entries.dropFirst(drop))
            backend.setString(
                namespace: Self.namespace,
                key: key,
                value: storedJSON,
                expiresAtMs: nowMs + ttlMs,
                nowMs: nowMs
            )
            writeTextIndexLocked(kept, environmentID: environmentID, nowMs: nowMs)
            return true
        }
    }

    public func remove(environmentID: String, artifactID: String, nowMs: Int64) {
        lock.withLock {
            backend.deleteKey(namespace: Self.namespace, key: detailKey(environmentID, artifactID))
            if var known = readCodableLocked([String].self, key: detailsIndexKey(environmentID), nowMs: nowMs) {
                let before = known.count
                known.removeAll { $0 == artifactID }
                if known.count != before {
                    writeCodableLocked(known, key: detailsIndexKey(environmentID), nowMs: nowMs)
                }
            }
            let entries = readTextIndexLocked(environmentID: environmentID, nowMs: nowMs)
            let kept = entries.filter { entry in
                guard textKeyArtifactID(entry.key, envID: environmentID) == artifactID else { return true }
                backend.deleteKey(namespace: Self.namespace, key: entry.key)
                return false
            }
            if kept.count != entries.count {
                writeTextIndexLocked(kept, environmentID: environmentID, nowMs: nowMs)
            }
            if let listed = readListLocked(environmentID: environmentID, nowMs: nowMs) {
                let filtered = listed.value.filter { $0.artifactId != artifactID }
                let env = StoredEnvelope(value: filtered.map(StoredArtifactRecord.init(from:)), savedAtMs: listed.savedAtMs)
                writeCodableLocked(env, key: listKey(environmentID), nowMs: nowMs)
            }
        }
    }

    public func clear(environmentID: String, nowMs: Int64) {
        lock.withLock {
            let textEntries = readTextIndexLocked(environmentID: environmentID, nowMs: nowMs)
            for entry in textEntries {
                backend.deleteKey(namespace: Self.namespace, key: entry.key)
            }
            let detailIDs = readCodableLocked([String].self, key: detailsIndexKey(environmentID), nowMs: nowMs) ?? []
            for id in detailIDs {
                backend.deleteKey(namespace: Self.namespace, key: detailKey(environmentID, id))
            }
            if let listed = readListLocked(environmentID: environmentID, nowMs: nowMs) {
                for rec in listed.value {
                    backend.deleteKey(namespace: Self.namespace, key: detailKey(environmentID, rec.artifactId))
                }
            }
            backend.deleteKey(namespace: Self.namespace, key: detailsIndexKey(environmentID))
            backend.deleteKey(namespace: Self.namespace, key: textIndexKey(environmentID))
            backend.deleteKey(namespace: Self.namespace, key: listKey(environmentID))
        }
    }

    public func pinnedIDs(environmentID: String, records: [ArtifactRecord], nowMs: Int64) -> Set<String> {
        lock.withLock {
            var ids = Set<String>()
            for record in records {
                if let count = record.pinnedCount, count > 0 {
                    ids.insert(record.artifactId)
                    continue
                }
                if let detail = readDetailLocked(environmentID: environmentID, artifactID: record.artifactId, nowMs: nowMs),
                   detail.value.hasPinnedVersion {
                    ids.insert(record.artifactId)
                }
            }
            return ids
        }
    }

    // MARK: - Locked Helpers

    private func readListLocked(environmentID: String, nowMs: Int64) -> CachedValue<[ArtifactRecord]>? {
        guard let env = readCodableLocked(StoredEnvelope<[StoredArtifactRecord]>.self, key: listKey(environmentID), nowMs: nowMs) else {
            return nil
        }
        return CachedValue(value: env.value.map { $0.toModel() }, savedAtMs: env.savedAtMs)
    }

    private func readDetailLocked(environmentID: String, artifactID: String, nowMs: Int64) -> CachedValue<ArtifactDetail>? {
        guard let env = readCodableLocked(StoredEnvelope<StoredArtifactDetail>.self, key: detailKey(environmentID, artifactID), nowMs: nowMs) else {
            return nil
        }
        return CachedValue(value: env.value.toModel(), savedAtMs: env.savedAtMs)
    }

    private func readTextIndexLocked(environmentID: String, nowMs: Int64) -> [(key: String, size: Int)] {
        guard let idx = readCodableLocked(TextIndex.self, key: textIndexKey(environmentID), nowMs: nowMs) else {
            return []
        }
        return idx.keys.enumerated().map { pos, key in
            let size = (idx.sizes != nil && pos < idx.sizes!.count) ? idx.sizes![pos] : Self.unknownTextBytes
            return (key: key, size: size)
        }
    }

    private func writeTextIndexLocked(_ entries: [(key: String, size: Int)], environmentID: String, nowMs: Int64) {
        let idx = TextIndex(keys: entries.map(\.key), sizes: entries.map(\.size))
        writeCodableLocked(idx, key: textIndexKey(environmentID), nowMs: nowMs)
    }

    private func readCodableLocked<T: Decodable>(_ type: T.Type, key: String, nowMs: Int64) -> T? {
        guard let raw = backend.getString(namespace: Self.namespace, key: key, nowMs: nowMs),
              let data = raw.data(using: .utf8) else {
            return nil
        }
        return try? JSONDecoder().decode(type, from: data)
    }

    private func writeCodableLocked<T: Encodable>(_ value: T, key: String, nowMs: Int64) {
        guard let data = try? JSONEncoder().encode(value),
              let json = String(data: data, encoding: .utf8) else {
            return
        }
        backend.setString(
            namespace: Self.namespace,
            key: key,
            value: json,
            expiresAtMs: nowMs + ttlMs,
            nowMs: nowMs
        )
    }
}
