import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Swift projections of Rust `MediaStudioStoreHandle` records
/// (`crates/goat2-client-ffi/src/domains_parity_ffi/media_studio_types.rs`).
public struct MediaStudioEnqueuedJob: Sendable, Equatable {
    public let jobID: String
    public let requestMethod: String
    public let requestParamsJSON: String
}

public struct MediaStudioDeletePlan: Sendable, Equatable {
    public let assetID: String
    public let method: String
    public let paramsJSON: String
    public let evictedLocalPath: String?
}

public struct MediaStudioExportRequest: Sendable, Equatable {
    public let environmentID: String
    public let method: String
    public let paramsJSON: String
}

public struct MediaStudioPreviewCacheStats: Sendable, Equatable {
    public let entryCount: UInt64
    public let totalBytes: UInt64
    public let maxBytes: UInt64
    public let maxEntries: UInt64
}

public struct MediaStudioChangeBatchSummary: Sendable, Equatable {
    public let fromRevision: UInt64
    public let revision: UInt64
    public let changeCount: Int
    public let hasMore: Bool
}

/// Thread-safe bridge over Rust `MediaStudioStoreHandle`
/// (`crates/goat2-client-ffi/src/domains_parity_ffi/media_studio.rs`).
public final class RustMediaStudioStoreBridge: @unchecked Sendable {
    public static let defaultMaxCacheBytes: UInt64 = 64 * 1024 * 1024
    public static let defaultMaxCacheEntries: UInt32 = 128

    public let environmentID: String
    private let lock = NSLock()

    #if canImport(GoatClientCore)
    private let handle: GoatClientCore.MediaStudioStoreHandle
    #else
    private struct FallbackAsset { let assetID: String; let kind: MediaKind; let prompt: String; let modelID: String; let createdAtMs: UInt64 }
    private struct FallbackJob { let jobID: String; let createdAtMs: UInt64; var isActive: Bool }
    private struct FallbackCacheEntry { let assetID: String; let localPath: String; let byteSize: UInt64; var lastAccessedMs: UInt64; let pinned: Bool }
    private var assetsByID: [String: FallbackAsset] = [:]
    private var activeFilter: MediaLibraryFilter = .all
    private var activeQuery = ""
    private var jobsByID: [String: FallbackJob] = [:]
    private var nextJobSeq: UInt64 = 0
    private var previewCache: [String: FallbackCacheEntry] = [:]
    private var previewBytes: UInt64 = 0
    private let maxCacheBytes: UInt64
    private let maxCacheEntries: UInt32
    private var revision: UInt64 = 0
    private var deliveredRevision: UInt64 = 0
    private var pendingChanges = 0
    #endif

    public init(environmentID: String, maxCacheBytes: UInt64? = nil, maxCacheEntries: UInt32? = nil) {
        let trimmed = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let effectiveEnv = trimmed.isEmpty ? "default" : trimmed
        self.environmentID = effectiveEnv
        #if canImport(GoatClientCore)
        if let maxCacheBytes, let maxCacheEntries {
            self.handle = GoatClientCore.MediaStudioStoreHandle.withCacheLimits(
                environmentId: effectiveEnv,
                maxCacheBytes: max(1, maxCacheBytes),
                maxCacheEntries: max(1, maxCacheEntries)
            )
        } else {
            self.handle = GoatClientCore.MediaStudioStoreHandle(environmentId: effectiveEnv)
        }
        #else
        self.maxCacheBytes = max(1, maxCacheBytes ?? Self.defaultMaxCacheBytes)
        self.maxCacheEntries = max(1, maxCacheEntries ?? Self.defaultMaxCacheEntries)
        #endif
    }

    public func syncAssets(_ items: [MediaLibraryItem]) {
        lock.withLock { for item in items { upsertLocked(item) } }
    }

    public func upsertAsset(_ item: MediaLibraryItem) {
        lock.withLock { upsertLocked(item) }
    }

    public func setFilter(_ filter: MediaLibraryFilter, query: String = "") {
        lock.withLock {
            #if canImport(GoatClientCore)
            try? handle.setFilter(filter: GoatClientCore.FfiMediaGalleryFilter(
                kind: Self.toFfiFilterKind(filter), source: nil, query: query
            ))
            #else
            activeFilter = filter
            activeQuery = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            recordChangeLocked()
            #endif
        }
    }

    public func filteredAssetIDs(filter: MediaLibraryFilter? = nil, query: String = "") -> [String] {
        lock.withLock {
            #if canImport(GoatClientCore)
            if let filter {
                try? handle.setFilter(filter: GoatClientCore.FfiMediaGalleryFilter(
                    kind: Self.toFfiFilterKind(filter), source: nil, query: query
                ))
            }
            return ((try? handle.filteredAssets()) ?? []).map(\.assetId)
            #else
            if let filter {
                activeFilter = filter
                activeQuery = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            }
            return assetsByID.values
                .filter { asset in
                    if activeFilter == .images, asset.kind != .image { return false }
                    if activeFilter == .videos, asset.kind != .video { return false }
                    guard !activeQuery.isEmpty else { return true }
                    return asset.prompt.lowercased().contains(activeQuery)
                        || asset.modelID.lowercased().contains(activeQuery)
                        || asset.assetID.lowercased().contains(activeQuery)
                }
                .sorted { ($0.createdAtMs != $1.createdAtMs) ? ($0.createdAtMs > $1.createdAtMs) : ($0.assetID < $1.assetID) }
                .map(\.assetID)
            #endif
        }
    }

    @discardableResult
    public func enqueueAndStartJob(
        provider: String, modelID: String, kind: MediaKind, aspectRatio: String?, prompt: String, nowMs: Int64
    ) throws -> MediaStudioEnqueuedJob {
        let normalizedRatio = Self.normalizedRustAspectRatio(aspectRatio)
        let effectiveProvider = Self.nonEmptyOrDefault(provider, fallback: "host")
        let effectiveModel = Self.nonEmptyOrDefault(modelID, fallback: "default")
        let ts = UInt64(max(0, nowMs))
        return try lock.withLock {
            #if canImport(GoatClientCore)
            let enqueued = try handle.enqueueGenerationJob(
                provider: effectiveProvider, modelId: effectiveModel, kind: Self.toFfiKind(kind),
                aspectRatio: normalizedRatio, prompt: prompt, nowMs: ts
            )
            _ = try handle.updateJobProgress(
                jobId: enqueued.job.jobId, nextStatus: .running, progressPercent: 1,
                outputAssetId: nil, errorMessage: nil, nowMs: ts
            )
            return MediaStudioEnqueuedJob(
                jobID: enqueued.job.jobId,
                requestMethod: enqueued.request.method,
                requestParamsJSON: enqueued.request.paramsJson
            )
            #else
            let trimmedPrompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmedPrompt.isEmpty, trimmedPrompt.count <= 8_192 else {
                throw MediaStudioClientError.invalidInput(reason: "Invalid media generation prompt.")
            }
            nextJobSeq &+= 1
            let jobID = String(format: "mjob_%06llu", nextJobSeq)
            jobsByID[jobID] = FallbackJob(jobID: jobID, createdAtMs: ts, isActive: true)
            recordChangeLocked()
            return MediaStudioEnqueuedJob(
                jobID: jobID, requestMethod: "media.generate",
                requestParamsJSON: "{\"jobId\":\"\(jobID)\",\"provider\":\"\(effectiveProvider)\",\"model\":\"\(effectiveModel)\",\"aspectRatio\":\"\(normalizedRatio)\"}"
            )
            #endif
        }
    }

    public func completeJob(jobID: String, outputAssetID: String?, nowMs: Int64) throws {
        try transitionJob(jobID: jobID, terminal: .completed, outputAssetID: outputAssetID, errorMessage: nil, nowMs: nowMs)
    }

    public func failJob(jobID: String, errorMessage: String?, nowMs: Int64) throws {
        try transitionJob(jobID: jobID, terminal: .failed, outputAssetID: nil, errorMessage: errorMessage, nowMs: nowMs)
    }

    public func cancelJob(jobID: String, nowMs: Int64) throws {
        try transitionJob(jobID: jobID, terminal: .cancelled, outputAssetID: nil, errorMessage: nil, nowMs: nowMs)
    }

    public func activeJobIDs() -> [String] {
        lock.withLock {
            #if canImport(GoatClientCore)
            return ((try? handle.activeJobs()) ?? []).map(\.jobId)
            #else
            return jobsByID.values.filter(\.isActive)
                .sorted { ($0.createdAtMs != $1.createdAtMs) ? ($0.createdAtMs < $1.createdAtMs) : ($0.jobID < $1.jobID) }
                .map(\.jobID)
            #endif
        }
    }

    @discardableResult
    public func putPreviewCache(
        assetID: String, localPath: String, byteSize: UInt64, mimeType: String, lastAccessedMs: Int64, pinned: Bool = false
    ) throws -> [String] {
        let ts = UInt64(max(0, lastAccessedMs))
        return try lock.withLock {
            #if canImport(GoatClientCore)
            return try handle.putPreviewCache(entry: GoatClientCore.FfiMediaPreviewCacheEntry(
                assetId: assetID, localPath: localPath, byteSize: byteSize, mimeType: mimeType,
                lastAccessedMs: ts, pinned: pinned
            ))
            #else
            try Self.validateFallbackCachePath(localPath)
            guard byteSize <= maxCacheBytes else {
                throw MediaStudioClientError.invalidInput(reason: "Preview cache entry exceeds budget.")
            }
            if let old = previewCache.removeValue(forKey: assetID) {
                previewBytes = previewBytes >= old.byteSize ? (previewBytes - old.byteSize) : 0
            }
            var evicted: [String] = []
            while previewCache.count >= Int(maxCacheEntries) || previewBytes + byteSize > maxCacheBytes {
                guard let victim = previewCache.values.filter({ !$0.pinned })
                    .min(by: { ($0.lastAccessedMs, $0.assetID) < ($1.lastAccessedMs, $1.assetID) }) else {
                    throw MediaStudioClientError.invalidInput(reason: "Preview cache budget exceeded by pinned entries.")
                }
                previewCache.removeValue(forKey: victim.assetID)
                previewBytes = previewBytes >= victim.byteSize ? (previewBytes - victim.byteSize) : 0
                evicted.append(victim.localPath)
            }
            previewCache[assetID] = FallbackCacheEntry(
                assetID: assetID, localPath: localPath, byteSize: byteSize, lastAccessedMs: ts, pinned: pinned
            )
            previewBytes += byteSize
            recordChangeLocked()
            return evicted
            #endif
        }
    }

    @discardableResult
    public func touchPreviewCache(assetID: String, nowMs: Int64) -> Bool {
        let ts = UInt64(max(0, nowMs))
        return lock.withLock {
            #if canImport(GoatClientCore)
            return (try? handle.touchPreviewCache(assetId: assetID, nowMs: ts)) ?? false
            #else
            guard var entry = previewCache[assetID] else { return false }
            entry.lastAccessedMs = ts
            previewCache[assetID] = entry
            return true
            #endif
        }
    }

    public func previewCacheStats() -> MediaStudioPreviewCacheStats {
        lock.withLock {
            #if canImport(GoatClientCore)
            if let s = try? handle.previewCacheStats() {
                return MediaStudioPreviewCacheStats(entryCount: s.entryCount, totalBytes: s.totalBytes, maxBytes: s.maxBytes, maxEntries: s.maxEntries)
            }
            return MediaStudioPreviewCacheStats(entryCount: 0, totalBytes: 0, maxBytes: Self.defaultMaxCacheBytes, maxEntries: UInt64(Self.defaultMaxCacheEntries))
            #else
            return MediaStudioPreviewCacheStats(entryCount: UInt64(previewCache.count), totalBytes: previewBytes, maxBytes: maxCacheBytes, maxEntries: UInt64(maxCacheEntries))
            #endif
        }
    }

    public func beginExport(assetID: String, destination: String) -> MediaStudioExportRequest? {
        lock.withLock {
            #if canImport(GoatClientCore)
            guard let spec = try? handle.buildExportRequest(assetId: assetID, destination: destination) else { return nil }
            return MediaStudioExportRequest(environmentID: spec.environmentId, method: spec.method, paramsJSON: spec.paramsJson)
            #else
            guard assetsByID[assetID] != nil, !destination.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            recordChangeLocked()
            return MediaStudioExportRequest(environmentID: environmentID, method: "media.asset.export", paramsJSON: "{\"assetId\":\"\(assetID)\",\"destination\":\"\(destination)\"}")
            #endif
        }
    }

    public func completeExport(assetID: String, exportedDestination: String?, errorReason: String?) {
        lock.withLock {
            #if canImport(GoatClientCore)
            try? handle.completeExport(assetId: assetID, exportedDestination: exportedDestination, errorReason: errorReason)
            #else
            if assetsByID[assetID] != nil { recordChangeLocked() }
            #endif
        }
    }

    public func planDelete(assetID: String) -> MediaStudioDeletePlan? {
        lock.withLock {
            #if canImport(GoatClientCore)
            guard let plan = try? handle.buildDeleteAssetPlan(assetId: assetID) else { return nil }
            return MediaStudioDeletePlan(assetID: plan.assetId, method: plan.request.method, paramsJSON: plan.request.paramsJson, evictedLocalPath: plan.evictedLocalPath)
            #else
            guard assetsByID.removeValue(forKey: assetID) != nil else { return nil }
            var evictedPath: String?
            if let removed = previewCache.removeValue(forKey: assetID) {
                previewBytes = previewBytes >= removed.byteSize ? (previewBytes - removed.byteSize) : 0
                if !previewCache.values.contains(where: { $0.localPath == removed.localPath }) { evictedPath = removed.localPath }
            }
            recordChangeLocked()
            return MediaStudioDeletePlan(assetID: assetID, method: "media.asset.delete", paramsJSON: "{\"assetId\":\"\(assetID)\"}", evictedLocalPath: evictedPath)
            #endif
        }
    }

    public func drainChanges(byteBudget: UInt64 = 0) -> MediaStudioChangeBatchSummary {
        lock.withLock {
            #if canImport(GoatClientCore)
            guard let batch = try? handle.drainChanges(byteBudget: byteBudget) else {
                return MediaStudioChangeBatchSummary(fromRevision: 0, revision: 0, changeCount: 0, hasMore: false)
            }
            return MediaStudioChangeBatchSummary(fromRevision: batch.fromRevision, revision: batch.revision, changeCount: batch.changes.count, hasMore: batch.hasMore)
            #else
            let from = deliveredRevision; deliveredRevision = revision
            let count = pendingChanges; pendingChanges = 0
            return MediaStudioChangeBatchSummary(fromRevision: from, revision: revision, changeCount: count, hasMore: false)
            #endif
        }
    }

    public func listenerFailures() -> UInt64 {
        #if canImport(GoatClientCore)
        return handle.listenerFailures()
        #else
        return 0
        #endif
    }

    // MARK: - Helpers

    private enum TerminalJobState { case completed, failed, cancelled }

    private func transitionJob(
        jobID: String, terminal: TerminalJobState, outputAssetID: String?, errorMessage: String?, nowMs: Int64
    ) throws {
        let ts = UInt64(max(0, nowMs))
        try lock.withLock {
            #if canImport(GoatClientCore)
            let (ffiStatus, percent): (GoatClientCore.FfiMediaJobStatus, UInt8) = switch terminal {
            case .completed: (.completed, 100)
            case .failed: (.failed, 0)
            case .cancelled: (.cancelled, 0)
            }
            _ = try handle.updateJobProgress(
                jobId: jobID, nextStatus: ffiStatus, progressPercent: percent,
                outputAssetId: outputAssetID, errorMessage: errorMessage, nowMs: ts
            )
            #else
            guard var job = jobsByID[jobID], job.isActive else { throw MediaStudioClientError.itemNotFound(id: jobID) }
            job.isActive = false
            jobsByID[jobID] = job
            recordChangeLocked()
            #endif
        }
    }

    private func upsertLocked(_ item: MediaLibraryItem) {
        #if canImport(GoatClientCore)
        try? handle.upsertAsset(asset: GoatClientCore.FfiMediaAsset(
            assetId: item.id, environmentId: environmentID, kind: Self.toFfiKind(item.kind), source: .generated,
            modelId: item.model.isEmpty ? nil : item.model, aspectRatio: Self.normalizedRustAspectRatio(item.aspectRatio),
            mimeType: item.mimeType ?? (item.kind == .video ? "video/mp4" : "image/png"),
            width: UInt32(clamping: item.width ?? 0), height: UInt32(clamping: item.height ?? 0),
            byteSize: UInt64(item.previewImageData?.count ?? 0), prompt: item.prompt.isEmpty ? nil : item.prompt,
            createdAtMs: UInt64(max(0, item.createdAtMs)), jobId: nil, exportState: .idle
        ))
        #else
        assetsByID[item.id] = FallbackAsset(
            assetID: item.id, kind: item.kind, prompt: item.prompt, modelID: item.model, createdAtMs: UInt64(max(0, item.createdAtMs))
        )
        recordChangeLocked()
        #endif
    }

    static func normalizedRustAspectRatio(_ raw: String?) -> String {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              let colon = trimmed.firstIndex(of: ":"),
              let w = UInt32(trimmed[..<colon]), let h = UInt32(trimmed[trimmed.index(after: colon)...]),
              (1...64).contains(w), (1...64).contains(h) else {
            return "1:1"
        }
        return "\(w):\(h)"
    }

    private static func nonEmptyOrDefault(_ value: String, fallback: String) -> String {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? fallback : trimmed
    }

    #if canImport(GoatClientCore)
    private static func toFfiKind(_ kind: MediaKind) -> GoatClientCore.FfiMediaAssetKind { kind == .video ? .video : .image }
    private static func toFfiFilterKind(_ filter: MediaLibraryFilter) -> GoatClientCore.FfiMediaAssetKind? {
        switch filter { case .images: return .image; case .videos: return .video; case .all, .saved: return nil }
    }
    #else
    private func recordChangeLocked() { revision &+= 1; pendingChanges += 1 }
    private static func validateFallbackCachePath(_ path: String) throws {
        guard !path.isEmpty, path.trimmingCharacters(in: .whitespacesAndNewlines) == path,
              !path.contains("\0"), !path.hasPrefix("/"), !path.contains("\\"),
              !(path.count >= 2 && path.first?.isLetter == true && path[path.index(after: path.startIndex)] == ":"),
              !path.split(separator: "/", omittingEmptySubsequences: false).contains(where: { $0.isEmpty || $0 == "." || $0 == ".." }) else {
            throw MediaStudioClientError.invalidInput(reason: "Invalid preview cache path.")
        }
    }
    #endif
}
