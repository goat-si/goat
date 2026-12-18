import Foundation

/// Maximum prompt length matching `goat2-client-core::domains::media_studio::MAX_MEDIA_PROMPT_CHARS`.
public let MAX_MEDIA_PROMPT_CHARS: Int = 8_192

/// Default bounded local preview cache byte budget (`64 MiB`).
public let DEFAULT_PREVIEW_CACHE_MAX_BYTES: UInt64 = 67_108_864

/// Default bounded local preview cache entry cap (`128`).
public let DEFAULT_PREVIEW_CACHE_MAX_ENTRIES: Int = 128

/// Lifecycle state of a media generation job (mirrors Rust `MediaJobStatus`).
public enum MediaJobStatus: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case queued, running, completed, failed, cancelled

    public var isTerminal: Bool {
        self == .completed || self == .failed || self == .cancelled
    }

    public var label: String {
        switch self {
        case .queued: "Queued"
        case .running: "Running"
        case .completed: "Completed"
        case .failed: "Failed"
        case .cancelled: "Cancelled"
        }
    }

    /// Monotonic transition rule matching `goat2_client_core::domains::media_studio::validation::is_valid_job_transition`.
    public func canTransition(to next: MediaJobStatus) -> Bool {
        switch self {
        case .queued: next == .running || next == .failed || next == .cancelled
        case .running: next == .running || next == .completed || next == .failed || next == .cancelled
        case .completed, .failed, .cancelled: false
        }
    }
}

/// Kind of media artifact stored in the Media Studio gallery.
public enum MediaAssetKind: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case image, video, audio

    public var label: String {
        switch self {
        case .image: "Image"
        case .video: "Video"
        case .audio: "Audio"
        }
    }

    public var sfSymbol: String {
        switch self {
        case .image: "photo"
        case .video: "film"
        case .audio: "waveform"
        }
    }
}

/// Origin of a gallery asset.
public enum MediaAssetSource: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case generated, uploaded

    public var label: String {
        switch self {
        case .generated: "Generated"
        case .uploaded: "Uploaded"
        }
    }
}

/// Export action progress state for an asset.
public enum MediaExportState: Sendable, Equatable, Hashable {
    case idle
    case exporting(destination: String)
    case exported(destination: String)
    case failed(reason: String)

    public var badgeLabel: String? {
        switch self {
        case .idle: nil
        case .exporting: "Exporting"
        case .exported: "Exported"
        case .failed: "Export failed"
        }
    }
}

/// Typed error surface matching Rust `MediaStudioDomainError` plus `.offline`.
public enum MediaStudioDomainError: Error, Sendable, Equatable, LocalizedError {
    case jobNotFound(jobId: String)
    case assetNotFound(assetId: String)
    case invalidTransition(jobId: String, from: MediaJobStatus, to: MediaJobStatus)
    case invalidProgress(percent: Int)
    case invalidPrompt(reason: String)
    case invalidAspectRatio(aspect: String)
    case cacheBudgetExceeded(entryBytes: UInt64, maxBytes: UInt64)
    case invalidCachePath(path: String, reason: String)
    case invalidExportDestination(reason: String)
    case environmentMismatch(expected: String, actual: String)
    case offline(reason: String)

    public var errorDescription: String? {
        switch self {
        case .jobNotFound(let id): "Media job '\(id)' was not found."
        case .assetNotFound(let id): "Media asset '\(id)' was not found."
        case .invalidTransition(let id, let from, let to):
            "Invalid transition for job '\(id)': \(from.rawValue) -> \(to.rawValue)."
        case .invalidProgress(let percent):
            "Invalid progress percent \(percent) (must be 0...100 and non-decreasing)."
        case .invalidPrompt(let reason): "Invalid media prompt: \(reason)"
        case .invalidAspectRatio(let aspect):
            "Invalid aspect ratio '\(aspect)' (expected W:H with values in 1...64)."
        case .cacheBudgetExceeded(let entryBytes, let maxBytes):
            "Preview cache budget exceeded (\(entryBytes) > \(maxBytes) bytes)."
        case .invalidCachePath(let path, let reason): "Invalid preview cache path '\(path)': \(reason)"
        case .invalidExportDestination(let reason): "Invalid export destination: \(reason)"
        case .environmentMismatch(let expected, let actual):
            "Asset environment '\(actual)' does not match '\(expected)'."
        case .offline(let reason): reason
        }
    }
}

/// One generated or uploaded asset tracked in the Media Studio gallery.
public struct MediaAsset: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { assetId }
    public let assetId: String
    public let environmentId: String
    public let kind: MediaAssetKind
    public let source: MediaAssetSource
    public let modelId: String?
    public let aspectRatio: String
    public let mimeType: String
    public let width: UInt32
    public let height: UInt32
    public let byteSize: UInt64
    public let prompt: String?
    public let createdAtMs: UInt64
    public let jobId: String?
    public var exportState: MediaExportState

    public init(
        assetId: String, environmentId: String, kind: MediaAssetKind, source: MediaAssetSource,
        modelId: String?, aspectRatio: String, mimeType: String, width: UInt32, height: UInt32,
        byteSize: UInt64, prompt: String?, createdAtMs: UInt64, jobId: String?,
        exportState: MediaExportState = .idle
    ) {
        self.assetId = assetId
        self.environmentId = environmentId
        self.kind = kind
        self.source = source
        self.modelId = modelId
        self.aspectRatio = aspectRatio
        self.mimeType = mimeType
        self.width = width
        self.height = height
        self.byteSize = byteSize
        self.prompt = prompt
        self.createdAtMs = createdAtMs
        self.jobId = jobId
        self.exportState = exportState
    }

    public var formattedResolution: String {
        (width == 0 || height == 0) ? kind.label : "\(width)×\(height)"
    }
}

/// Active or historical media generation job with aspect/model metadata and progress tracking.
public struct MediaGenerationJob: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { jobId }
    public let jobId: String
    public let environmentId: String
    public let provider: String
    public let modelId: String
    public let kind: MediaAssetKind
    public let aspectRatio: String
    public let prompt: String
    public var status: MediaJobStatus
    public var progressPercent: Int
    public var errorMessage: String?
    public var outputAssetId: String?
    public let createdAtMs: UInt64
    public var updatedAtMs: UInt64

    public init(
        jobId: String, environmentId: String, provider: String, modelId: String,
        kind: MediaAssetKind, aspectRatio: String, prompt: String, status: MediaJobStatus,
        progressPercent: Int, errorMessage: String? = nil, outputAssetId: String? = nil,
        createdAtMs: UInt64, updatedAtMs: UInt64
    ) {
        self.jobId = jobId
        self.environmentId = environmentId
        self.provider = provider
        self.modelId = modelId
        self.kind = kind
        self.aspectRatio = aspectRatio
        self.prompt = prompt
        self.status = status
        self.progressPercent = progressPercent
        self.errorMessage = errorMessage
        self.outputAssetId = outputAssetId
        self.createdAtMs = createdAtMs
        self.updatedAtMs = updatedAtMs
    }
}

/// Entry tracked in the bounded local preview cache manifest.
public struct MediaPreviewCacheEntry: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { assetId }
    public let assetId: String
    public let localPath: String
    public let byteSize: UInt64
    public let mimeType: String
    public var lastAccessedMs: UInt64
    public let pinned: Bool

    public init(
        assetId: String, localPath: String, byteSize: UInt64,
        mimeType: String, lastAccessedMs: UInt64, pinned: Bool = false
    ) {
        self.assetId = assetId
        self.localPath = localPath
        self.byteSize = byteSize
        self.mimeType = mimeType
        self.lastAccessedMs = lastAccessedMs
        self.pinned = pinned
    }
}

/// Aggregate occupancy stats for the local preview cache manifest.
public struct MediaPreviewCacheStats: Sendable, Equatable, Hashable {
    public let entryCount: UInt64
    public let totalBytes: UInt64
    public let maxBytes: UInt64
    public let maxEntries: UInt64

    public init(
        entryCount: UInt64 = 0, totalBytes: UInt64 = 0,
        maxBytes: UInt64 = DEFAULT_PREVIEW_CACHE_MAX_BYTES,
        maxEntries: UInt64 = UInt64(DEFAULT_PREVIEW_CACHE_MAX_ENTRIES)
    ) {
        self.entryCount = entryCount
        self.totalBytes = totalBytes
        self.maxBytes = maxBytes
        self.maxEntries = maxEntries
    }
}

/// Deterministic filter for browsing the Media Studio gallery.
public struct MediaGalleryFilter: Sendable, Equatable, Hashable {
    public var kind: MediaAssetKind?
    public var source: MediaAssetSource?
    public var query: String

    public init(kind: MediaAssetKind? = nil, source: MediaAssetSource? = nil, query: String = "") {
        self.kind = kind
        self.source = source
        self.query = query
    }

    public var isDefault: Bool {
        kind == nil && source == nil && query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public func matches(_ asset: MediaAsset) -> Bool {
        if let kind, asset.kind != kind { return false }
        if let source, asset.source != source { return false }
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !needle.isEmpty else { return true }
        if let prompt = asset.prompt, prompt.lowercased().contains(needle) { return true }
        if let modelId = asset.modelId, modelId.lowercased().contains(needle) { return true }
        return asset.assetId.lowercased().contains(needle)
    }
}

/// Combined RPC plan and optional evicted local preview cache path for deleting an asset.
public struct MediaDeletePlan: Sendable, Equatable, Hashable {
    public let assetId: String
    public let evictedLocalPath: String?
    public let rpcMethod: String

    public init(assetId: String, evictedLocalPath: String? = nil, rpcMethod: String = "media.asset.delete") {
        self.assetId = assetId
        self.evictedLocalPath = evictedLocalPath
        self.rpcMethod = rpcMethod
    }
}

/// Snapshot returned by `MediaStudioClientProtocol.loadSnapshot(filter:)`.
public struct MediaStudioSnapshot: Sendable, Equatable {
    public let assets: [MediaAsset]
    public let jobs: [MediaGenerationJob]
    public let cacheStats: MediaPreviewCacheStats

    public init(assets: [MediaAsset], jobs: [MediaGenerationJob], cacheStats: MediaPreviewCacheStats) {
        self.assets = assets
        self.jobs = jobs
        self.cacheStats = cacheStats
    }
}

/// Async client contract for the Media Studio domain (implemented by UniFFI bridge or Preview actor).
public protocol MediaStudioClientProtocol: Sendable {
    func loadSnapshot(filter: MediaGalleryFilter) async throws -> MediaStudioSnapshot
    func enqueueGenerationJob(
        provider: String, modelId: String, kind: MediaAssetKind,
        aspectRatio: String, prompt: String, nowMs: UInt64
    ) async throws -> MediaGenerationJob
    func updateJobProgress(
        jobId: String, nextStatus: MediaJobStatus, progressPercent: Int,
        outputAssetId: String?, errorMessage: String?, nowMs: UInt64
    ) async throws -> MediaGenerationJob
    func exportAsset(assetId: String, destination: String) async throws -> MediaAsset
    func deleteAsset(assetId: String) async throws -> MediaDeletePlan
    func previewCacheStats() async throws -> MediaPreviewCacheStats
}

/// Deterministic in-memory actor mirroring `MediaStudioStore` invariants for previews and unit tests.
public actor PreviewMediaStudioClient: MediaStudioClientProtocol {
    private let environmentId: String
    private var assetsById: [String: MediaAsset]
    private var jobsById: [String: MediaGenerationJob]
    private var previewCache: [String: MediaPreviewCacheEntry]
    private var previewCacheBytes: UInt64
    private let maxCacheBytes: UInt64
    private let maxCacheEntries: Int
    private var nextJobSeq: UInt64 = 0
    private var isOffline: Bool
    private var forcedExportFailureReason: String?

    public init(
        assets: [MediaAsset] = MediaAsset.previewCatalog,
        jobs: [MediaGenerationJob] = MediaGenerationJob.previewJobs,
        isOffline: Bool = false
    ) {
        self.environmentId = assets.first?.environmentId ?? jobs.first?.environmentId ?? "env-mac-studio"
        self.assetsById = Dictionary(uniqueKeysWithValues: assets.map { ($0.assetId, $0) })
        self.jobsById = Dictionary(uniqueKeysWithValues: jobs.map { ($0.jobId, $0) })
        self.maxCacheBytes = DEFAULT_PREVIEW_CACHE_MAX_BYTES
        self.maxCacheEntries = DEFAULT_PREVIEW_CACHE_MAX_ENTRIES
        self.isOffline = isOffline

        var cache: [String: MediaPreviewCacheEntry] = [:]
        var totalBytes: UInt64 = 0
        for asset in assets {
            let thumbBytes = min(asset.byteSize, 262_144)
            if totalBytes &+ thumbBytes <= DEFAULT_PREVIEW_CACHE_MAX_BYTES, cache.count < DEFAULT_PREVIEW_CACHE_MAX_ENTRIES {
                cache[asset.assetId] = MediaPreviewCacheEntry(
                    assetId: asset.assetId, localPath: "previews/\(asset.assetId).thumb",
                    byteSize: thumbBytes, mimeType: asset.mimeType, lastAccessedMs: asset.createdAtMs
                )
                totalBytes &+= thumbBytes
            }
        }
        self.previewCache = cache
        self.previewCacheBytes = totalBytes
    }

    public func setOffline(_ offline: Bool) { self.isOffline = offline }
    public func setForcedExportFailure(reason: String?) { self.forcedExportFailureReason = reason }

    public func loadSnapshot(filter: MediaGalleryFilter) async throws -> MediaStudioSnapshot {
        try requireOnline()
        let filteredAssets = assetsById.values
            .filter { filter.matches($0) }
            .sorted { $0.createdAtMs != $1.createdAtMs ? $0.createdAtMs > $1.createdAtMs : $0.assetId < $1.assetId }
        let sortedJobs = jobsById.values.sorted {
            $0.createdAtMs != $1.createdAtMs ? $0.createdAtMs < $1.createdAtMs : $0.jobId < $1.jobId
        }
        return MediaStudioSnapshot(assets: filteredAssets, jobs: sortedJobs, cacheStats: currentCacheStats())
    }

    public func enqueueGenerationJob(
        provider: String, modelId: String, kind: MediaAssetKind,
        aspectRatio: String, prompt: String, nowMs: UInt64
    ) async throws -> MediaGenerationJob {
        try requireOnline()
        try MediaStudioValidation.validatePrompt(prompt)
        try MediaStudioValidation.validateAspectRatio(aspectRatio)
        let trimmedProvider = provider.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedModel = modelId.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedProvider.isEmpty || trimmedModel.isEmpty {
            throw MediaStudioDomainError.invalidPrompt(reason: "provider and model_id must be non-empty")
        }
        nextJobSeq &+= 1
        let jobId = String(format: "mjob_%06llu", nextJobSeq)
        let job = MediaGenerationJob(
            jobId: jobId, environmentId: environmentId, provider: trimmedProvider, modelId: trimmedModel,
            kind: kind, aspectRatio: aspectRatio, prompt: prompt.trimmingCharacters(in: .whitespacesAndNewlines),
            status: .queued, progressPercent: 0, createdAtMs: nowMs, updatedAtMs: nowMs
        )
        jobsById[jobId] = job
        return job
    }

    public func updateJobProgress(
        jobId: String, nextStatus: MediaJobStatus, progressPercent: Int,
        outputAssetId: String?, errorMessage: String?, nowMs: UInt64
    ) async throws -> MediaGenerationJob {
        try requireOnline()
        guard progressPercent >= 0, progressPercent <= 100 else {
            throw MediaStudioDomainError.invalidProgress(percent: progressPercent)
        }
        guard var job = jobsById[jobId] else {
            throw MediaStudioDomainError.jobNotFound(jobId: jobId)
        }
        guard job.status.canTransition(to: nextStatus) else {
            throw MediaStudioDomainError.invalidTransition(jobId: jobId, from: job.status, to: nextStatus)
        }
        if nextStatus == .running && progressPercent < job.progressPercent {
            throw MediaStudioDomainError.invalidProgress(percent: progressPercent)
        }
        job.status = nextStatus
        job.progressPercent = nextStatus == .completed ? 100 : (nextStatus == .queued ? 0 : progressPercent)
        if let outputAssetId { job.outputAssetId = outputAssetId }
        if let errorMessage { job.errorMessage = errorMessage }
        job.updatedAtMs = nowMs
        jobsById[jobId] = job
        return job
    }

    public func exportAsset(assetId: String, destination: String) async throws -> MediaAsset {
        try requireOnline()
        let trimmedDest = destination.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedDest.isEmpty || trimmedDest.contains("\0") {
            throw MediaStudioDomainError.invalidExportDestination(reason: "destination cannot be empty or contain NUL")
        }
        guard var asset = assetsById[assetId] else {
            throw MediaStudioDomainError.assetNotFound(assetId: assetId)
        }
        asset.exportState = forcedExportFailureReason.map { .failed(reason: $0) } ?? .exported(destination: trimmedDest)
        assetsById[assetId] = asset
        return asset
    }

    public func deleteAsset(assetId: String) async throws -> MediaDeletePlan {
        try requireOnline()
        guard assetsById.removeValue(forKey: assetId) != nil else {
            throw MediaStudioDomainError.assetNotFound(assetId: assetId)
        }
        var evictedPath: String?
        if let removed = previewCache.removeValue(forKey: assetId) {
            previewCacheBytes = previewCacheBytes >= removed.byteSize ? (previewCacheBytes - removed.byteSize) : 0
            if !previewCache.values.contains(where: { $0.localPath == removed.localPath }) {
                evictedPath = removed.localPath
            }
        }
        return MediaDeletePlan(assetId: assetId, evictedLocalPath: evictedPath, rpcMethod: "media.asset.delete")
    }

    public func previewCacheStats() async throws -> MediaPreviewCacheStats {
        try requireOnline()
        return currentCacheStats()
    }

    private func requireOnline() throws {
        if isOffline {
            throw MediaStudioDomainError.offline(
                reason: "Host is offline. Reconnect to browse, generate, export, or delete media."
            )
        }
    }

    private func currentCacheStats() -> MediaPreviewCacheStats {
        MediaPreviewCacheStats(
            entryCount: UInt64(previewCache.count), totalBytes: previewCacheBytes,
            maxBytes: maxCacheBytes, maxEntries: UInt64(maxCacheEntries)
        )
    }
}
