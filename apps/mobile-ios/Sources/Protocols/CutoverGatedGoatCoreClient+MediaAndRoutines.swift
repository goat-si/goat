import Foundation

extension CutoverGatedGoatCoreClient {
    // MARK: - Media Studio

    public func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        try await ensureCutoverAllowed(operation: "loading media capabilities")
        return try await underlying.fetchMediaCapabilities(environmentId: environmentId)
    }

    public func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        try await ensureCutoverAllowed(operation: "loading media library")
        return try await underlying.fetchMediaLibrary(environmentId: environmentId, query: query)
    }

    public func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        try await ensureCutoverAllowed(operation: "updating media item")
        return try await underlying.updateMediaLibraryItem(environmentId: environmentId, itemId: itemId, saved: saved)
    }

    public func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        try await ensureCutoverAllowed(operation: "deleting media item")
        try await underlying.deleteMediaLibraryItem(environmentId: environmentId, itemId: itemId)
    }

    public func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        try await ensureCutoverAllowed(operation: "generating media")
        return try await underlying.generateMedia(environmentId: environmentId, request: request)
    }

    public func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        try await ensureCutoverAllowed(operation: "uploading media reference")
        return try await underlying.uploadMediaInput(environmentId: environmentId, data: data, mimeType: mimeType)
    }

    public func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse {
        try await ensureCutoverAllowed(operation: "updating media provider")
        return try await underlying.setMediaProviderEnabled(environmentId: environmentId, provider: provider, enabled: enabled)
    }

    public func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse {
        try await ensureCutoverAllowed(operation: "saving media provider key")
        return try await underlying.saveMediaProviderKey(environmentId: environmentId, provider: provider, apiKey: apiKey)
    }

    public func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        try await ensureCutoverAllowed(operation: "removing media provider key")
        return try await underlying.deleteMediaProviderKey(environmentId: environmentId, provider: provider)
    }

    public func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        try await ensureCutoverAllowed(operation: "loading media file")
        return try await underlying.resolveMediaFileURL(environmentId: environmentId, path: path)
    }

    public func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        try await ensureCutoverAllowed(operation: "downloading media file")
        return try await underlying.downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: fileName,
            mimeType: mimeType
        )
    }

    // MARK: - ScheduledTasks (Settings lane)

    public func loadScheduledTasks(environmentID: String) async throws -> GoatScheduledTasksResult {
        try await ensureCutoverAllowed(operation: "loading scheduled tasks")
        return try await underlying.loadScheduledTasks(environmentID: environmentID)
    }

    public func setScheduledTaskEnabled(environmentID: String, taskID: String, enabled: Bool) async throws {
        try await ensureCutoverAllowed(operation: "updating scheduled task")
        try await underlying.setScheduledTaskEnabled(environmentID: environmentID, taskID: taskID, enabled: enabled)
    }

    public func runScheduledTaskNow(environmentID: String, taskID: String) async throws {
        try await ensureCutoverAllowed(operation: "running scheduled task")
        try await underlying.runScheduledTaskNow(environmentID: environmentID, taskID: taskID)
    }
}
