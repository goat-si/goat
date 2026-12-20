import Foundation

/// Load lifecycle state for Media Studio (`mediaStudioStore.ts:60` + fail-closed `.notAttached`).
public enum MediaStudioLoadStatus: Sendable, Equatable {
    case idle
    case loading
    case ready
    case error
    case notAttached
}

/// Capabilities fetch status (`capabilitiesStore.ts:9`).
public enum MediaCapabilitiesStatus: Sendable, Equatable {
    case idle
    case loading
    case ready
    case error
}

/// One in-flight or failed generation tile (`mediaStudioStore.ts:46-55`).
public struct MediaPendingJob: Identifiable, Sendable, Equatable {
    public enum Status: Sendable, Equatable {
        case running
        case failed
    }

    public let id: String
    public let kind: MediaKind
    public let request: MediaGenerateRequest
    public let prompt: String
    public let aspectRatio: String?
    public let startedAtMs: Int64
    public var status: Status
    public var error: String?

    public init(
        id: String,
        kind: MediaKind,
        request: MediaGenerateRequest,
        prompt: String,
        aspectRatio: String?,
        startedAtMs: Int64,
        status: Status = .running,
        error: String? = nil
    ) {
        self.id = id
        self.kind = kind
        self.request = request
        self.prompt = prompt
        self.aspectRatio = aspectRatio
        self.startedAtMs = startedAtMs
        self.status = status
        self.error = error
    }

    public func elapsedSeconds(nowMs: Int64) -> Int {
        max(0, Int((nowMs - startedAtMs) / 1000))
    }
}

/// Per-environment session cache preserving Media Studio drafts, library items, and pending/failed jobs
/// across screen navigation, matching RN `useMobileMediaStudio.ts:29-59` and `events.ts:4-17`.
@MainActor
public final class MediaStudioSessionCache {
    public static let shared = MediaStudioSessionCache()

    private var entries: [String: MediaStudioViewModel] = [:]

    public init() {}

    /// Returns the existing per-environment `MediaStudioViewModel` (re-attaching `client` so a fresh
    /// transport handle is used without losing drafts or in-flight jobs), or creates and caches one.
    public func viewModel(
        for environmentId: String,
        client: any MediaStudioClientProtocol
    ) -> MediaStudioViewModel {
        let key = environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        if let existing = entries[key] {
            existing.attachClient(client)
            return existing
        }
        let created = MediaStudioViewModel(environmentId: environmentId, client: client)
        entries[key] = created
        return created
    }

    /// Updates a per-environment draft before navigating (mirrors RN `openMobileMediaStudio` in `events.ts:19-25`).
    public func updateDraft(
        for environmentId: String,
        client: any MediaStudioClientProtocol,
        _ transform: (MediaStudioDraft) -> MediaStudioDraft
    ) {
        let vm = viewModel(for: environmentId, client: client)
        vm.draft = transform(vm.draft)
    }

    public func remove(environmentId: String) {
        let key = environmentId.trimmingCharacters(in: .whitespacesAndNewlines)
        entries.removeValue(forKey: key)?.dispose()
    }

    public func clearAll() {
        for vm in entries.values { vm.dispose() }
        entries.removeAll()
    }
}

/// Normalized picked photo ready for upload as a Media Studio reference (`MobileMediaPromptCapsule.tsx:76-87`).
public struct MediaStudioPickedImage: Sendable, Equatable {
    public let data: Data
    public let mimeType: String
    public let previewURL: String?

    public init(data: Data, mimeType: String, previewURL: String? = nil) {
        self.data = data
        self.mimeType = mimeType
        self.previewURL = previewURL
    }
}

public extension MediaStudioViewModel {
    /// Maximum references accepted by the photo picker, matching RN `PROVIDER_SEND_TURN_MAX_ATTACHMENTS`
    /// in `pickComposerImages` (`apps/mobile/src/lib/composerImages.ts:987,1038`).
    static let maxPhotoPickerReferences = 100

    /// Remaining slots available for the multi-select photo picker (accounting for in-flight uploads).
    var remainingPhotoPickerSlots: Int {
        max(0, Self.maxPhotoPickerReferences - (draft.references.count + reservedReferenceSlots))
    }

    /// Uploads a batch of picked photos sequentially via `enqueueReferenceUploads`, matching RN `pickPhotos`
    /// (`MobileMediaPromptCapsule.tsx:76-87`).
    @discardableResult
    func uploadReferences(_ pickedImages: [MediaStudioPickedImage]) async -> Bool {
        let task = enqueueReferenceUploads(pickedImages) { $0 }
        return await withTaskCancellationHandler {
            await task.value
        } onCancel: {
            task.cancel()
        }
    }

    /// Runs a tracked, cancellable reference-upload batch on `MediaStudioViewModel`, cancelled automatically
    /// by `dispose()`. Enforces `maxPhotoPickerReferences` per item so early decode/upload failures do not
    /// starve trailing valid items of remaining slots.
    @discardableResult
    func enqueueReferenceUploads<Item: Sendable>(
        _ items: [Item],
        resolve: @escaping @Sendable (Item) async throws -> MediaStudioPickedImage?
    ) -> Task<Bool, Never> {
        let token = UUID()
        let task = Task { @MainActor [weak self] () -> Bool in
            defer { self?.uploadTasks.removeValue(forKey: token) }
            guard let self, !Task.isCancelled, !self.disposed else { return false }
            guard !items.isEmpty else { return true }
            guard self.remainingPhotoPickerSlots > 0 else {
                self.capsuleHint = "Could not add image"
                return false
            }

            var allSucceeded = true
            for item in items {
                guard !Task.isCancelled, !self.disposed else { return false }
                guard self.remainingPhotoPickerSlots > 0 else {
                    self.capsuleHint = "Could not add image"
                    allSucceeded = false
                    break
                }
                let picked: MediaStudioPickedImage?
                do {
                    picked = try await resolve(item)
                } catch is CancellationError {
                    return false
                } catch {
                    if !Task.isCancelled && !self.disposed {
                        self.capsuleHint = "Could not add image"
                    }
                    allSucceeded = false
                    continue
                }
                guard !Task.isCancelled, !self.disposed else { return false }
                guard let picked else {
                    self.capsuleHint = "Could not add image"
                    allSucceeded = false
                    continue
                }
                let ok = await self.uploadReference(
                    data: picked.data,
                    mimeType: picked.mimeType,
                    previewURL: picked.previewURL
                )
                if !ok {
                    if Task.isCancelled || self.disposed { return false }
                    allSucceeded = false
                }
            }
            return allSucceeded
        }
        uploadTasks[token] = task
        return task
    }

    // MARK: - Providers Sheet Mutations

    func toggleProvider(_ provider: String, enabled: Bool) async {
        busyProviderId = provider
        providerErrorMessage = nil
        let activeBefore = resolvedModel
        do {
            let updated = try await client.setMediaProviderEnabled(
                environmentId: environmentId,
                provider: provider,
                enabled: enabled
            )
            guard !disposed else { return }
            capabilities = updated
            capabilitiesStatus = .ready
            if !enabled, let activeBefore, activeBefore.provider == provider, draft.modelId == nil {
                // Pin disabled route so resolution returns nil ("Choose model") instead of silently switching.
                draft.provider = activeBefore.provider
                draft.modelId = activeBefore.modelId
            }
        } catch {
            providerErrorMessage = MediaStudioLogic.sanitizeError(
                error.localizedDescription,
                fallback: "Could not update provider"
            )
        }
        busyProviderId = nil
    }

    func saveProviderKey(_ provider: String, apiKey: String) async -> Bool {
        let trimmed = apiKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        busyProviderId = provider
        providerErrorMessage = nil
        var succeeded = false
        do {
            let updated = try await client.saveMediaProviderKey(
                environmentId: environmentId,
                provider: provider,
                apiKey: trimmed
            )
            guard !disposed else { return false }
            capabilities = updated
            capabilitiesStatus = .ready
            succeeded = true
        } catch {
            providerErrorMessage = MediaStudioLogic.sanitizeError(
                error.localizedDescription,
                fallback: "Could not save API key"
            )
        }
        busyProviderId = nil
        return succeeded
    }

    func deleteProviderKey(_ provider: String) async {
        busyProviderId = provider
        providerErrorMessage = nil
        let activeBefore = resolvedModel
        do {
            let updated = try await client.deleteMediaProviderKey(
                environmentId: environmentId,
                provider: provider
            )
            guard !disposed else { return }
            capabilities = updated
            capabilitiesStatus = .ready
            if let activeBefore, activeBefore.provider == provider, draft.modelId == nil {
                draft.provider = activeBefore.provider
                draft.modelId = activeBefore.modelId
            }
        } catch {
            providerErrorMessage = MediaStudioLogic.sanitizeError(
                error.localizedDescription,
                fallback: "Could not remove API key"
            )
        }
        busyProviderId = nil
    }

    // MARK: - Transport-Backed File Download for Sharing (`mobileMediaShare.ts`)

    /// Downloads the media item through the paired host transport into a local file URL suitable for sharing,
    /// preserving filename and MIME type across every accepted URL scheme (`http`, `https`, `file`, and `/api/...`).
    func prepareShareFile(for item: MediaLibraryItem) async throws -> MediaDownloadedFile {
        let resolvedMime = item.mimeType ?? (item.kind == .video ? "video/mp4" : "image/png")
        let preferredName = Self.resolvedShareFileName(item: item, mimeType: resolvedMime)

        if let rawURL = item.url?.trimmingCharacters(in: .whitespacesAndNewlines), !rawURL.isEmpty {
            if !rawURL.hasPrefix("/") {
                guard let parsed = URL(string: rawURL),
                      let scheme = parsed.scheme?.lowercased(),
                      scheme == "https" || scheme == "http" || scheme == "file"
                else {
                    throw MediaStudioClientError.invalidInput(reason: "Media unavailable")
                }
            }
            let downloaded = try await client.downloadMediaFile(
                environmentId: environmentId,
                path: rawURL,
                fileName: preferredName,
                mimeType: resolvedMime
            )
            guard downloaded.localFileURL.isFileURL else {
                throw MediaStudioClientError.invalidInput(reason: "Downloaded media must be a local file.")
            }
            return downloaded
        }

        if let data = item.previewImageData, !data.isEmpty {
            let dir = FileManager.default.temporaryDirectory
                .appendingPathComponent("goat-media-share", isDirectory: true)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let dest = dir.appendingPathComponent(preferredName)
            try data.write(to: dest, options: .atomic)
            return MediaDownloadedFile(localFileURL: dest, fileName: preferredName, mimeType: resolvedMime)
        }

        throw MediaStudioClientError.invalidInput(reason: "Media unavailable")
    }

    private static func resolvedShareFileName(item: MediaLibraryItem, mimeType: String?) -> String {
        let raw = item.fileName.trimmingCharacters(in: .whitespacesAndNewlines)
        let base = URL(fileURLWithPath: raw).lastPathComponent
        let ext: String
        switch mimeType?.lowercased() {
        case "image/png": ext = "png"
        case "image/jpeg", "image/jpg": ext = "jpg"
        case "image/webp": ext = "webp"
        case "image/gif": ext = "gif"
        case "video/mp4": ext = "mp4"
        case "video/quicktime": ext = "mov"
        case "video/webm": ext = "webm"
        default: ext = item.kind == .video ? "mp4" : "png"
        }
        if !base.isEmpty && base != "/" && base != "." {
            if URL(fileURLWithPath: base).pathExtension.isEmpty {
                return "\(base).\(ext)"
            }
            return base
        }
        return "\(item.id).\(ext)"
    }
}
