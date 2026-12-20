import Foundation

/// Typed error surface for Media Studio client operations.
public enum MediaStudioClientError: Error, Sendable, Equatable, LocalizedError {
    case itemNotFound(id: String)
    case providerNotFound(provider: String)
    case invalidInput(reason: String)
    case offline(reason: String)

    public var errorDescription: String? {
        switch self {
        case .itemNotFound(let id):
            return "Media item '\(id)' was not found."
        case .providerNotFound(let provider):
            return "Media provider '\(provider)' was not found."
        case .invalidInput(let reason):
            return reason
        case .offline(let reason):
            return reason
        }
    }
}

/// Async transport seam for Media Studio, mirroring `apps/mobile/src/features/media-gen/api.ts`.
public protocol MediaStudioClientProtocol: Sendable {
    func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse
    func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage
    func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem
    func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws
    func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult
    func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult
    func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse
    func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse
    func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse
    func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL
    func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile
}

/// Adapter connecting `GoatCoreClientProtocol` into `MediaStudioClientProtocol`.
public struct GoatCoreMediaStudioClient: MediaStudioClientProtocol {
    private let core: any GoatCoreClientProtocol

    public init(core: any GoatCoreClientProtocol) {
        self.core = core
    }

    public func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        try await core.fetchMediaCapabilities(environmentId: environmentId)
    }

    public func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        try await core.fetchMediaLibrary(environmentId: environmentId, query: query)
    }

    public func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        try await core.updateMediaLibraryItem(environmentId: environmentId, itemId: itemId, saved: saved)
    }

    public func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        try await core.deleteMediaLibraryItem(environmentId: environmentId, itemId: itemId)
    }

    public func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        try await core.generateMedia(environmentId: environmentId, request: request)
    }

    public func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        try await core.uploadMediaInput(environmentId: environmentId, data: data, mimeType: mimeType)
    }

    public func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse {
        try await core.setMediaProviderEnabled(environmentId: environmentId, provider: provider, enabled: enabled)
    }

    public func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse {
        try await core.saveMediaProviderKey(environmentId: environmentId, provider: provider, apiKey: apiKey)
    }

    public func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        try await core.deleteMediaProviderKey(environmentId: environmentId, provider: provider)
    }

    public func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        try await core.resolveMediaFileURL(environmentId: environmentId, path: path)
    }

    public func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        try await core.downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: fileName,
            mimeType: mimeType
        )
    }
}

/// Deterministic in-memory Media Studio actor for Preview/Demo mode and unit tests.
public actor PreviewMediaStudioClient: MediaStudioClientProtocol {
    private var itemsById: [String: MediaLibraryItem]
    private var providers: [MediaProviderStatus]
    private var baseModels: [MediaModelCapability]
    private var isOffline: Bool
    private var nextSeq: Int = 1
    private var generatedByClientRequestId: [String: MediaGenerationResult] = [:]

    public init(
        items: [MediaLibraryItem] = MediaStudioPreviewFixtures.sampleItems,
        capabilities: MediaCapabilitiesResponse = MediaStudioPreviewFixtures.sampleCapabilities,
        isOffline: Bool = false
    ) {
        self.itemsById = Dictionary(uniqueKeysWithValues: items.map { ($0.id, $0) })
        self.providers = capabilities.providers
        self.baseModels = capabilities.models
        self.isOffline = isOffline
    }

    public func setOffline(_ offline: Bool) {
        isOffline = offline
    }

    public func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        try requireOnline()
        return currentCapabilities()
    }

    public func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        try requireOnline()
        let sorted = itemsById.values
            .filter { MediaStudioLogic.itemMatchesFilter($0, filter: query.filter) }
            .sorted { lhs, rhs in
                if lhs.createdAtMs != rhs.createdAtMs { return lhs.createdAtMs > rhs.createdAtMs }
                return lhs.id > rhs.id
            }

        let startIndex: Int
        if let cursor = query.cursor, let parsed = Int(cursor), parsed >= 0 {
            startIndex = min(parsed, sorted.count)
        } else {
            startIndex = 0
        }
        let endIndex = min(startIndex + query.limit, sorted.count)
        let slice = Array(sorted[startIndex..<endIndex])
        let nextCursor = endIndex < sorted.count ? String(endIndex) : nil
        return MediaLibraryPage(items: slice, nextCursor: nextCursor, total: sorted.count)
    }

    public func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        try requireOnline()
        guard var item = itemsById[itemId] else {
            throw MediaStudioClientError.itemNotFound(id: itemId)
        }
        item.saved = saved
        itemsById[itemId] = item
        return item
    }

    public func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        try requireOnline()
        guard itemsById.removeValue(forKey: itemId) != nil else {
            throw MediaStudioClientError.itemNotFound(id: itemId)
        }
    }

    public func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        try requireOnline()
        let requestKey: String?
        let model: String
        let provider: String
        let aspect: String
        let sourceItemId: String?
        let durationMs: Int?

        switch request {
        case .generateImage(let args):
            requestKey = args.clientRequestId
            model = args.model
            provider = args.provider ?? "codex_cli"
            aspect = args.aspectRatio ?? "1:1"
            sourceItemId = nil
            durationMs = nil
        case .editImage(let args):
            requestKey = args.clientRequestId
            model = args.model
            provider = args.provider ?? "codex_cli"
            aspect = args.aspectRatio ?? "1:1"
            sourceItemId = itemsById.values.first(where: { args.referenceImages.contains($0.inputPath) })?.id
            durationMs = nil
        case .generateVideo(let args):
            requestKey = args.clientRequestId
            model = args.model
            provider = args.provider ?? "xai"
            aspect = args.aspectRatio ?? "16:9"
            sourceItemId = nil
            durationMs = (args.durationSeconds ?? 6) * 1000
        }

        if let requestKey, let cached = generatedByClientRequestId[requestKey] {
            return cached
        }

        let seq = nextSeq
        nextSeq += 1
        let itemId = String(format: "media-gen-%04d", seq)
        let isVideo = request.kind == .video
        let dims = MediaStudioPreviewFixtures.dimensions(for: aspect)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000) + Int64(seq)
        let ext = isVideo ? "mp4" : "png"
        let item = MediaLibraryItem(
            id: itemId,
            kind: request.kind,
            operation: request.operation,
            prompt: request.prompt,
            provider: provider,
            model: model,
            aspectRatio: aspect,
            width: dims.width,
            height: dims.height,
            durationMs: durationMs,
            saved: false,
            createdAtMs: nowMs,
            fileName: "\(itemId).\(ext)",
            inputPath: ".goat/media/\(itemId).\(ext)",
            url: "/api/media-gen/file/\(itemId)",
            thumbUrl: isVideo ? nil : "/api/media-gen/file/\(itemId)?thumb=1",
            urlsExpireAtMs: nowMs + 3_600_000,
            sourceItemId: sourceItemId,
            previewImageData: isVideo ? nil : MediaStudioPreviewFixtures.makeStudioArtworkPNG(seed: seq, aspectRatio: aspect)
        )
        itemsById[itemId] = item
        let result = MediaGenerationResult(libraryItemId: itemId, attachmentId: nil, url: item.url)
        if let requestKey {
            generatedByClientRequestId[requestKey] = result
        }
        return result
    }

    public func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        try requireOnline()
        guard !data.isEmpty else {
            throw MediaStudioClientError.invalidInput(reason: "Image data is empty.")
        }
        let seq = nextSeq
        nextSeq += 1
        let ext: String
        switch mimeType {
        case "image/jpeg": ext = "jpg"
        case "image/webp": ext = "webp"
        case "image/gif": ext = "gif"
        default: ext = "png"
        }
        return MediaInputUploadResult(
            path: ".goat/media/inputs/input-\(seq).\(ext)",
            mimeType: mimeType,
            sizeBytes: data.count
        )
    }

    public func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse {
        try requireOnline()
        guard let index = providers.firstIndex(where: { $0.provider == provider }) else {
            throw MediaStudioClientError.providerNotFound(provider: provider)
        }
        providers[index].enabled = enabled
        return currentCapabilities()
    }

    public func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse {
        try requireOnline()
        guard let index = providers.firstIndex(where: { $0.provider == provider }) else {
            throw MediaStudioClientError.providerNotFound(provider: provider)
        }
        let trimmed = apiKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw MediaStudioClientError.invalidInput(reason: "API key cannot be empty.")
        }
        providers[index].hasStoredKey = true
        providers[index].detected = true
        providers[index].enabled = true
        return currentCapabilities()
    }

    public func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        try requireOnline()
        guard let index = providers.firstIndex(where: { $0.provider == provider }) else {
            throw MediaStudioClientError.providerNotFound(provider: provider)
        }
        providers[index].hasStoredKey = false
        providers[index].detected = false
        return currentCapabilities()
    }

    public func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        try requireOnline()
        if let direct = URL(string: path), let scheme = direct.scheme?.lowercased(),
           scheme == "https" || scheme == "http" || scheme == "file"
        {
            return direct
        }
        guard let item = itemsById.values.first(where: { $0.url == path || $0.thumbUrl == path }),
              let data = item.previewImageData
        else {
            throw MediaStudioClientError.itemNotFound(id: path)
        }
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-media-preview", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let safeName = item.fileName.isEmpty ? "\(item.id).png" : item.fileName
        let fileURL = dir.appendingPathComponent("\(item.id)-\(safeName)")
        if !FileManager.default.fileExists(atPath: fileURL.path) {
            try data.write(to: fileURL, options: .atomic)
        }
        return fileURL
    }

    public func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        try requireOnline()
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-media-share", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)

        if let direct = URL(string: path), direct.isFileURL,
           FileManager.default.fileExists(atPath: direct.path)
        {
            let resolvedName = Self.sanitizedDownloadName(
                preferred: fileName ?? direct.lastPathComponent,
                fallbackStem: "media",
                mimeType: mimeType
            )
            let dest = dir.appendingPathComponent(resolvedName)
            if dest != direct {
                if FileManager.default.fileExists(atPath: dest.path) {
                    try FileManager.default.removeItem(at: dest)
                }
                try FileManager.default.copyItem(at: direct, to: dest)
            }
            return MediaDownloadedFile(localFileURL: dest, fileName: resolvedName, mimeType: mimeType)
        }

        if let item = itemsById.values.first(where: { $0.url == path || $0.thumbUrl == path }),
           let data = item.previewImageData
        {
            let resolvedMime = mimeType ?? item.mimeType ?? (item.kind == .video ? "video/mp4" : "image/png")
            let resolvedName = Self.sanitizedDownloadName(
                preferred: fileName ?? item.fileName,
                fallbackStem: item.id,
                mimeType: resolvedMime
            )
            let dest = dir.appendingPathComponent(resolvedName)
            try data.write(to: dest, options: .atomic)
            return MediaDownloadedFile(localFileURL: dest, fileName: resolvedName, mimeType: resolvedMime)
        }

        throw MediaStudioClientError.itemNotFound(id: path)
    }

    private static func sanitizedDownloadName(preferred: String?, fallbackStem: String, mimeType: String?) -> String {
        let raw = (preferred ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let base = URL(fileURLWithPath: raw).lastPathComponent
        let ext = Self.fileExtension(for: mimeType)
        if !base.isEmpty && base != "/" && base != "." {
            if URL(fileURLWithPath: base).pathExtension.isEmpty, let ext {
                return "\(base).\(ext)"
            }
            return base
        }
        return "\(fallbackStem).\(ext ?? "bin")"
    }

    private static func fileExtension(for mimeType: String?) -> String? {
        switch mimeType?.lowercased() {
        case "image/png": return "png"
        case "image/jpeg", "image/jpg": return "jpg"
        case "image/webp": return "webp"
        case "image/gif": return "gif"
        case "video/mp4": return "mp4"
        case "video/quicktime": return "mov"
        case "video/webm": return "webm"
        default: return nil
        }
    }

    private func requireOnline() throws {
        if isOffline {
            throw MediaStudioClientError.offline(reason: "Could not reach the host. Check your connection and try again.")
        }
    }

    private func currentCapabilities() -> MediaCapabilitiesResponse {
        let providerById = Dictionary(uniqueKeysWithValues: providers.map { ($0.provider, $0) })
        let resolvedModels = baseModels.map { model -> MediaModelCapability in
            let configured: Bool
            if let status = providerById[model.provider] {
                let ready: Bool
                if status.routeKind == .byosCli {
                    ready = MediaStudioLogic.providerCliAuth(status) == .signedIn
                } else {
                    ready = status.hasStoredKey || status.detected
                }
                configured = status.enabled && ready
            } else {
                configured = model.configured
            }
            return MediaModelCapability(
                provider: model.provider,
                modelId: model.modelId,
                displayName: model.displayName,
                routeKind: model.routeKind,
                configured: configured,
                operations: model.operations,
                aspectRatios: model.aspectRatios,
                resolutions: model.resolutions,
                durationsSeconds: model.durationsSeconds,
                maxReferenceImages: model.maxReferenceImages,
                supportsFirstFrame: model.supportsFirstFrame,
                supportsMask: model.supportsMask,
                supportsAudio: model.supportsAudio,
                r2vMaxResolution: model.r2vMaxResolution
            )
        }
        return MediaCapabilitiesResponse(models: resolvedModels, providers: providers)
    }
}
