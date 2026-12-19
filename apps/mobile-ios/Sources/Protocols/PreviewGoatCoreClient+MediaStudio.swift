import Foundation

extension PreviewGoatCoreClient {
    // MARK: - Media Studio

    public func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        try checkForcedError()
        return try await mediaStudioBacking.fetchMediaCapabilities(environmentId: environmentId)
    }

    public func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        try checkForcedError()
        return try await mediaStudioBacking.fetchMediaLibrary(environmentId: environmentId, query: query)
    }

    public func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        try checkForcedError()
        return try await mediaStudioBacking.updateMediaLibraryItem(environmentId: environmentId, itemId: itemId, saved: saved)
    }

    public func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        try checkForcedError()
        try await mediaStudioBacking.deleteMediaLibraryItem(environmentId: environmentId, itemId: itemId)
    }

    public func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        try checkForcedError()
        return try await mediaStudioBacking.generateMedia(environmentId: environmentId, request: request)
    }

    public func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        try checkForcedError()
        return try await mediaStudioBacking.uploadMediaInput(environmentId: environmentId, data: data, mimeType: mimeType)
    }

    public func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse {
        try checkForcedError()
        return try await mediaStudioBacking.setMediaProviderEnabled(environmentId: environmentId, provider: provider, enabled: enabled)
    }

    public func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse {
        try checkForcedError()
        return try await mediaStudioBacking.saveMediaProviderKey(environmentId: environmentId, provider: provider, apiKey: apiKey)
    }

    public func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        try checkForcedError()
        return try await mediaStudioBacking.deleteMediaProviderKey(environmentId: environmentId, provider: provider)
    }

    public func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        try checkForcedError()
        return try await mediaStudioBacking.resolveMediaFileURL(environmentId: environmentId, path: path)
    }

    public func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        try checkForcedError()
        return try await mediaStudioBacking.downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: fileName,
            mimeType: mimeType
        )
    }
}
