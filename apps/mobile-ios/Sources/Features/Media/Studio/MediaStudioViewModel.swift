import Foundation
import Observation

/// Observable MainActor ViewModel implementing RN `MobileMediaStudioScreen` + `useMobileMediaStudio`.
@Observable
@MainActor
public final class MediaStudioViewModel {
    public let environmentId: String
    public private(set) var client: any MediaStudioClientProtocol
    public let rustStore: RustMediaStudioStoreBridge
    private let nowProvider: @Sendable () -> Int64
    private let pageSize: Int
    private let requestIdGenerator: @Sendable () -> String

    public private(set) var filter: MediaLibraryFilter = .all
    public private(set) var items: [MediaLibraryItem] = []
    public private(set) var status: MediaStudioLoadStatus = .idle
    public private(set) var errorMessage: String?
    public private(set) var nextCursor: String?
    public private(set) var total: Int = 0
    public private(set) var loadingMore: Bool = false
    public private(set) var pendingJobs: [MediaPendingJob] = []
    public private(set) var lastCreatedId: String?

    public internal(set) var capabilitiesStatus: MediaCapabilitiesStatus = .idle
    public internal(set) var capabilities: MediaCapabilitiesResponse?
    public private(set) var capabilitiesError: String?

    public var draft: MediaStudioDraft = .empty
    public var viewerItemId: String?
    public var isPickingReference: Bool = false
    public var isProvidersSheetPresented: Bool = false
    public var isMaskCanvasPresented: Bool = false
    public private(set) var maskPreviewData: Data?
    public private(set) var isUploadingMask: Bool = false
    public var activeOptionSheet: MediaStudioOptionKind?
    public var capsuleHint: String?
    public private(set) var nowMs: Int64

    public internal(set) var busyProviderId: String?
    public internal(set) var providerErrorMessage: String?
    /// Monotonically increases whenever library refresh invalidates expiring media URLs.
    public private(set) var mediaURLGeneration: UInt64 = 0

    private var listEpoch: UInt64 = 0
    private var listTask: Task<Void, Never>?
    private var capabilitiesTask: Task<Void, Never>?
    private var generationTasks: [String: Task<Void, Never>] = [:]
    private var rustJobIDByLocalID: [String: String] = [:]
    var uploadTasks: [UUID: Task<Bool, Never>] = [:]
    var reservedReferenceSlots: Int = 0
    private var resolvedFileURLsByPath: [String: URL] = [:]
    var disposed = false

    public init(
        environmentId: String = "env-mac-studio",
        client: any MediaStudioClientProtocol,
        pageSize: Int = 60,
        nowProvider: @escaping @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) },
        requestIdGenerator: @escaping @Sendable () -> String = { "mg-\(UUID().uuidString.prefix(12).lowercased())" }
    ) {
        self.environmentId = environmentId
        self.client = client
        self.rustStore = RustMediaStudioStoreBridge(environmentID: environmentId)
        self.pageSize = pageSize
        self.nowProvider = nowProvider
        self.requestIdGenerator = requestIdGenerator
        self.nowMs = nowProvider()
    }

    // MARK: - Derived State

    public var hasProviders: Bool {
        !(capabilities?.providers.isEmpty ?? true)
    }

    public var configuredModels: [MediaModelCapability] {
        MediaStudioLogic.filterConfiguredModels(capabilities, operation: draft.mode.operation)
    }

    public var resolvedModel: MediaModelCapability? {
        MediaStudioLogic.resolveModel(capabilities: capabilities, draft: draft)
    }

    public var canGenerate: Bool {
        guard let model = resolvedModel, model.configured else { return false }
        return !draft.prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public var availableRatios: [String] {
        MediaStudioLogic.availableRatios(model: resolvedModel)
    }

    public var activeRatio: String? {
        if let chosen = draft.aspectRatio, availableRatios.contains(chosen) {
            return chosen
        }
        return availableRatios.first
    }

    public var activeResolution: String? {
        guard let model = resolvedModel, !model.resolutions.isEmpty else { return nil }
        if let chosen = draft.resolution, model.resolutions.contains(chosen) {
            return chosen
        }
        return model.resolutions.first
    }

    public var activeDurationSeconds: Int? {
        guard let model = resolvedModel, !model.durationsSeconds.isEmpty else { return nil }
        if let chosen = draft.durationSeconds, model.durationsSeconds.contains(chosen) {
            return chosen
        }
        return model.durationsSeconds.first
    }

    public var hasRunningJobs: Bool {
        pendingJobs.contains { $0.status == .running }
    }

    public var masonryColumns: [[MediaLibraryItem]] {
        MediaStudioLogic.balanceMasonryColumns(items, columnCount: 2) { item in
            MediaStudioLogic.aspectRatio(ratio: item.aspectRatio, width: item.width, height: item.height)
        }
    }

    public var isFiltered: Bool {
        filter != .all
    }

    /// True when the active draft can paint an inpainting mask (Edit mode, source image attached,
    /// and the active edit model supports masks).
    public var canEditMask: Bool {
        draft.mode == .edit && !draft.references.isEmpty && (resolvedModel?.supportsMask == true)
    }

    public var primaryMaskReference: MediaStudioReference? {
        draft.references.first
    }

    public func openMaskCanvas() {
        guard canEditMask else { return }
        isMaskCanvasPresented = true
    }

    @discardableResult
    public func applyMaskPNG(_ pngData: Data) async -> Bool {
        guard !Task.isCancelled, !disposed, !pngData.isEmpty,
              await AIDataConsentGate.shared.confirm(aiDataRecipient, in: aiDataMaskScope, joins: true) else { return false }
        isUploadingMask = true
        defer { isUploadingMask = false }
        do {
            let uploaded = try await client.uploadMediaInput(
                environmentId: environmentId,
                data: pngData,
                mimeType: "image/png"
            )
            guard !Task.isCancelled, !disposed else { return false }
            draft.maskPath = uploaded.path
            maskPreviewData = pngData
            return true
        } catch is CancellationError {
            return false
        } catch {
            if !Task.isCancelled && !disposed {
                capsuleHint = MediaL10n.couldNotAddImage()
            }
            return false
        }
    }

    public func clearMask() {
        draft.maskPath = nil
        maskPreviewData = nil
    }

    public func tickClock() {
        nowMs = nowProvider()
    }

    public func item(withId id: String) -> MediaLibraryItem? {
        items.first { $0.id == id }
    }

    /// Re-attaches the active transport client when a cached per-environment session is reopened.
    public func attachClient(_ next: any MediaStudioClientProtocol) {
        client = next
        if status == .notAttached && !environmentId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            status = .idle
            capabilitiesStatus = .idle
        }
    }

    /// Clears cached host-resolved URLs and bumps `mediaURLGeneration` so open tiles/viewer re-resolve.
    public func invalidateResolvedURLs() {
        resolvedFileURLsByPath.removeAll()
        mediaURLGeneration &+= 1
    }

    /// Resolves a host-relative `/api/media-gen/file/...` path through the paired host transport (`environmentMediaUri.ts`).
    public func resolveFileURL(path: String) async -> URL? {
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let direct = URL(string: trimmed),
           let scheme = direct.scheme?.lowercased(),
           (scheme == "https" || scheme == "http" || scheme == "file")
        {
            return direct
        }
        if let cached = resolvedFileURLsByPath[trimmed] {
            return cached
        }
        guard !disposed else { return nil }
        do {
            let resolved = try await client.resolveMediaFileURL(environmentId: environmentId, path: trimmed)
            guard !disposed else { return nil }
            resolvedFileURLsByPath[trimmed] = resolved
            return resolved
        } catch {
            return nil
        }
    }

    // MARK: - Lifecycle & Library Loading

    public func loadInitial() async {
        guard !environmentId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            status = .notAttached
            return
        }
        async let caps: Void = loadCapabilities(force: false)
        async let lib: Void = (status == .idle ? refresh() : refreshIfStaleAsync())
        _ = await (caps, lib)
    }

    public func loadCapabilities(force: Bool = false) async {
        guard !disposed else { return }
        if !force && capabilitiesStatus == .ready { return }
        capabilitiesTask?.cancel()
        capabilitiesStatus = .loading
        capabilitiesError = nil

        let previous = capabilities
        let task = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let fetched = try await self.client.fetchMediaCapabilities(environmentId: self.environmentId)
                guard !Task.isCancelled, !self.disposed else { return }
                self.pinImplicitModelBeforeCapabilitiesChange(previous: previous)
                self.capabilities = fetched
                self.capabilitiesStatus = .ready
                self.capabilitiesError = nil
            } catch is CancellationError {
                return
            } catch let coreError as GoatCoreError where Self.isNotAttached(coreError) {
                guard !Task.isCancelled, !self.disposed else { return }
                self.status = .notAttached
                self.capabilitiesStatus = .error
                self.capabilities = nil
            } catch {
                guard !Task.isCancelled, !self.disposed else { return }
                self.pinImplicitModelBeforeCapabilitiesChange(previous: previous)
                self.capabilities = nil
                self.capabilitiesStatus = .error
                self.capabilitiesError = error.localizedDescription
            }
        }
        capabilitiesTask = task
        await task.value
    }

    public func setFilter(_ nextFilter: MediaLibraryFilter) {
        if nextFilter == filter && status != .idle { return }
        filter = nextFilter
        rustStore.setFilter(nextFilter)
        items = items.filter { MediaStudioLogic.itemMatchesFilter($0, filter: nextFilter) }
        nextCursor = nil
        status = .loading
        errorMessage = nil
        listTask?.cancel()
        listTask = Task { @MainActor [weak self] in
            guard let self, !Task.isCancelled else { return }
            await self.loadFirstPage(limit: self.pageSize)
        }
    }

    public func refresh() async {
        listTask?.cancel()
        listTask = nil
        await loadFirstPage(limit: pageSize)
    }

    /// Awaits the currently scheduled filter/stale-refresh task if one is running (deterministic test/lifecycle seam).
    public func awaitActiveListLoad() async {
        await listTask?.value
    }

    /// Awaits all currently running generation tasks to finish (deterministic test/lifecycle seam).
    public func awaitPendingGenerations() async {
        let tasks = Array(generationTasks.values)
        for task in tasks {
            await task.value
        }
    }

    public func refreshIfStale() {
        if status == .ready && MediaStudioLogic.urlsStale(items, nowMs: nowProvider()) {
            let limit = min(100, max(pageSize, items.count))
            listTask?.cancel()
            listTask = Task { @MainActor [weak self] in
                await self?.loadFirstPage(limit: limit)
            }
        }
    }

    private func refreshIfStaleAsync() async {
        if status == .ready && MediaStudioLogic.urlsStale(items, nowMs: nowProvider()) {
            let limit = min(100, max(pageSize, items.count))
            await loadFirstPage(limit: limit)
        }
    }

    public func loadMore() async {
        guard let cursor = nextCursor, !loadingMore, status == .ready, !disposed else { return }
        let expectedEpoch = listEpoch
        let currentFilter = filter
        loadingMore = true
        do {
            let page = try await client.fetchMediaLibrary(
                environmentId: environmentId,
                query: MediaLibraryQuery(filter: currentFilter, cursor: cursor, limit: pageSize)
            )
            guard expectedEpoch == listEpoch, !disposed else { return }
            items = MediaStudioLogic.mergeLibraryItems(current: items, incoming: page.items)
            rustStore.syncAssets(page.items)
            nextCursor = page.nextCursor
            total = page.total
            loadingMore = false
        } catch is CancellationError {
            if expectedEpoch == listEpoch { loadingMore = false }
        } catch {
            guard expectedEpoch == listEpoch, !disposed else { return }
            loadingMore = false
            errorMessage = MediaStudioLogic.sanitizeError(error.localizedDescription, fallback: MediaL10n.errLoadMore())
        }
    }

    private func loadFirstPage(limit: Int) async {
        guard !disposed, !Task.isCancelled else { return }
        guard !environmentId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            status = .notAttached
            return
        }
        listEpoch &+= 1
        let expectedEpoch = listEpoch
        let requestedFilter = filter
        let previousStatus = status
        status = (!items.isEmpty && status == .ready) ? .ready : .loading
        errorMessage = nil

        do {
            let page = try await client.fetchMediaLibrary(
                environmentId: environmentId,
                query: MediaLibraryQuery(filter: requestedFilter, cursor: nil, limit: limit)
            )
            guard expectedEpoch == listEpoch, !Task.isCancelled, !disposed else { return }
            items = page.items
            rustStore.syncAssets(page.items)
            rustStore.setFilter(requestedFilter)
            nextCursor = page.nextCursor
            total = page.total
            status = .ready
            errorMessage = nil
            loadingMore = false
            // Renew cached file links when the library refreshes so expiring host links stay fresh.
            resolvedFileURLsByPath.removeAll()
            mediaURLGeneration &+= 1
        } catch is CancellationError {
            if expectedEpoch == listEpoch && status == .loading {
                status = previousStatus == .idle ? .idle : previousStatus
            }
        } catch let coreError as GoatCoreError where Self.isNotAttached(coreError) {
            guard expectedEpoch == listEpoch, !disposed else { return }
            status = .notAttached
            errorMessage = nil
        } catch {
            guard expectedEpoch == listEpoch, !Task.isCancelled, !disposed else { return }
            status = .error
            errorMessage = MediaStudioLogic.sanitizeError(error.localizedDescription, fallback: MediaL10n.errLoadLibrary())
        }
    }

    // MARK: - Library Mutations (Optimistic with Rollback)

    public func toggleSaved(itemId: String) async {
        guard let existing = items.first(where: { $0.id == itemId }) else { return }
        await setSaved(itemId: itemId, saved: !existing.saved)
    }

    public func setSaved(itemId: String, saved: Bool) async {
        guard let before = items.first(where: { $0.id == itemId }) else { return }
        let expectedEpoch = listEpoch
        if filter == .saved && !saved {
            items.removeAll { $0.id == itemId }
            total = max(0, total - 1)
        } else if let idx = items.firstIndex(where: { $0.id == itemId }) {
            items[idx].saved = saved
        }
        do {
            let fresh = try await client.updateMediaLibraryItem(environmentId: environmentId, itemId: itemId, saved: saved)
            guard !disposed else { return }
            rustStore.upsertAsset(fresh)
            if MediaStudioLogic.itemMatchesFilter(fresh, filter: filter),
               let idx = items.firstIndex(where: { $0.id == itemId })
            {
                items[idx] = fresh
            }
        } catch {
            guard !disposed else { return }
            if expectedEpoch == listEpoch && MediaStudioLogic.itemMatchesFilter(before, filter: filter) {
                let wasRemoved = !items.contains(where: { $0.id == itemId })
                items = MediaStudioLogic.mergeLibraryItems(current: items.filter { $0.id != itemId }, incoming: [before])
                if wasRemoved { total += 1 }
            }
            errorMessage = MediaStudioLogic.sanitizeError(error.localizedDescription, fallback: MediaL10n.errUpdateItem())
        }
    }

    public func remove(itemId: String) async {
        let before = items.first(where: { $0.id == itemId })
        let expectedEpoch = listEpoch
        if before != nil {
            items.removeAll { $0.id == itemId }
            total = max(0, total - 1)
        }
        let deletePlan = rustStore.planDelete(assetID: itemId)
        do {
            try await client.deleteMediaLibraryItem(environmentId: environmentId, itemId: itemId)
            _ = deletePlan
        } catch {
            guard !disposed, let before else { return }
            rustStore.upsertAsset(before)
            if expectedEpoch == listEpoch && MediaStudioLogic.itemMatchesFilter(before, filter: filter) {
                items = MediaStudioLogic.mergeLibraryItems(current: items, incoming: [before])
                total += 1
            }
            errorMessage = MediaStudioLogic.sanitizeError(error.localizedDescription, fallback: MediaL10n.errDeleteItem())
        }
    }

    // MARK: - Prompt & Generation

    @discardableResult
    public func submitGeneration() -> MediaStudioBuildResult {
        capsuleHint = nil
        let result = MediaStudioLogic.buildRequest(draft: draft, model: resolvedModel)
        switch result {
        case .failure(let issue):
            capsuleHint = issue.capsuleHint
            return result
        case .ok(let request, let count):
            // The second tap of a double tap. The same picture again on purpose comes later than this.
            let now = nowProvider()
            if pendingJobs.contains(where: { $0.status == .running && $0.request == request && (0..<1_000).contains(now - $0.startedAtMs) }) { return result }
            guard AIDataConsentGate.shared.allows(aiDataRecipient, in: aiDataScope, resume: { [weak self] in self?.submitGeneration() }) else {
                return result
            }
            let parallelCount = request.operation == .generateVideo ? 1 : max(1, min(MediaStudioDraft.maxCount, count))
            for _ in 0..<parallelCount {
                startJob(request: request, reuseId: nil)
            }
            return result
        }
    }

    public func cancelJob(id: String) {
        generationTasks.removeValue(forKey: id)?.cancel()
        if let rustID = rustJobIDByLocalID.removeValue(forKey: id) {
            try? rustStore.cancelJob(jobID: rustID, nowMs: nowProvider())
        }
        pendingJobs.removeAll { $0.id == id }
    }

    public func dismissJob(id: String) {
        pendingJobs.removeAll { $0.id == id }
    }

    @discardableResult
    public func retryJob(id: String) -> String? {
        guard let job = pendingJobs.first(where: { $0.id == id && $0.status == .failed }) else {
            return nil
        }
        guard AIDataConsentGate.shared.allows(aiDataRecipient(retrying: job.request), in: aiDataScope, resume: { [weak self] in self?.retryJob(id: id) }) else { return nil }
        pendingJobs.removeAll { $0.id == id }
        return startJob(request: job.request, reuseId: job.id)
    }

    @discardableResult
    private func startJob(request: MediaGenerateRequest, reuseId: String?) -> String {
        let jobId = reuseId ?? requestIdGenerator()
        let sentRequest = request.withClientRequestId(jobId)
        let startedAt = nowProvider()
        nowMs = startedAt
        let job = MediaPendingJob(
            id: jobId,
            kind: request.kind,
            request: request,
            prompt: request.prompt,
            aspectRatio: request.aspectRatio,
            startedAtMs: startedAt,
            status: .running,
            error: nil
        )
        pendingJobs.insert(job, at: 0)
        let (providerName, modelName): (String, String) = {
            switch request {
            case .generateImage(let a): return (a.provider ?? "host", a.model)
            case .editImage(let a): return (a.provider ?? "host", a.model)
            case .generateVideo(let a): return (a.provider ?? "host", a.model)
            }
        }()
        if let enqueued = try? rustStore.enqueueAndStartJob(
            provider: providerName,
            modelID: modelName,
            kind: request.kind,
            aspectRatio: request.aspectRatio,
            prompt: request.prompt,
            nowMs: startedAt
        ) {
            rustJobIDByLocalID[jobId] = enqueued.jobID
        }

        let task = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let result = try await self.client.generateMedia(environmentId: self.environmentId, request: sentRequest)
                self.generationTasks.removeValue(forKey: jobId)
                let rustID = self.rustJobIDByLocalID.removeValue(forKey: jobId)
                guard !Task.isCancelled, !self.disposed else {
                    if let rustID { try? self.rustStore.cancelJob(jobID: rustID, nowMs: self.nowProvider()) }
                    return
                }
                if let rustID {
                    try? self.rustStore.completeJob(jobID: rustID, outputAssetID: result.libraryItemId, nowMs: self.nowProvider())
                }
                self.pendingJobs.removeAll { $0.id == jobId }
                if let createdId = result.libraryItemId {
                    self.lastCreatedId = createdId
                }
                await self.refresh()
            } catch is CancellationError {
                self.generationTasks.removeValue(forKey: jobId)
                if let rustID = self.rustJobIDByLocalID.removeValue(forKey: jobId) {
                    try? self.rustStore.cancelJob(jobID: rustID, nowMs: self.nowProvider())
                }
                return
            } catch {
                self.generationTasks.removeValue(forKey: jobId)
                let sanitized = MediaStudioLogic.sanitizeError(
                    error.localizedDescription,
                    fallback: MediaL10n.generationFailed()
                )
                if let rustID = self.rustJobIDByLocalID.removeValue(forKey: jobId) {
                    try? self.rustStore.failJob(jobID: rustID, errorMessage: sanitized, nowMs: self.nowProvider())
                }
                guard !Task.isCancelled, !self.disposed else { return }
                if let idx = self.pendingJobs.firstIndex(where: { $0.id == jobId }) {
                    self.pendingJobs[idx].status = .failed
                    self.pendingJobs[idx].error = sanitized
                }
            }
        }
        generationTasks[jobId] = task
        return jobId
    }

    // MARK: - References & Item Actions

    public func uploadReference(data: Data, mimeType: String, previewURL: String? = nil) async -> Bool {
        guard !Task.isCancelled, !disposed else { return false }
        guard MediaStudioLogic.supportedUploadMimeTypes.contains(mimeType) else {
            capsuleHint = MediaL10n.couldNotAddImage()
            return false
        }
        guard remainingPhotoPickerSlots > 0 else {
            capsuleHint = MediaL10n.couldNotAddImage()
            return false
        }
        reservedReferenceSlots += 1
        defer { reservedReferenceSlots = max(0, reservedReferenceSlots - 1) }
        guard await AIDataConsentGate.shared.confirm(aiDataRecipient, in: aiDataScope, joins: true) else { return false }
        do {
            let uploaded = try await client.uploadMediaInput(environmentId: environmentId, data: data, mimeType: mimeType)
            guard !Task.isCancelled, !disposed else { return false }
            guard draft.references.count < Self.maxPhotoPickerReferences else {
                capsuleHint = MediaL10n.couldNotAddImage()
                return false
            }
            let reference = MediaStudioReference(
                path: uploaded.path,
                previewUrl: previewURL,
                itemId: nil,
                previewImageData: data
            )
            draft.references.append(reference)
            return true
        } catch is CancellationError {
            return false
        } catch {
            if !Task.isCancelled && !disposed {
                capsuleHint = MediaL10n.couldNotAddImage()
            }
            return false
        }
    }

    public func removeReference(at index: Int) {
        guard draft.references.indices.contains(index) else { return }
        draft.references.remove(at: index)
        if index == 0 || draft.references.isEmpty {
            clearMask()
        }
    }

    public func beginPickingFromLibrary() {
        setFilter(.images)
        isPickingReference = true
    }

    public func cancelPickingFromLibrary() {
        isPickingReference = false
    }

    public func handleTileTap(_ item: MediaLibraryItem) {
        if isPickingReference {
            draft = MediaStudioLogic.draftFromItem(draft: draft, item: item, intent: .reference)
            isPickingReference = false
        } else {
            viewerItemId = item.id
        }
    }

    public func applyEditFromViewer(_ item: MediaLibraryItem) {
        draft = MediaStudioLogic.draftFromItem(draft: draft, item: item, intent: .edit)
        maskPreviewData = nil
        viewerItemId = nil
    }

    public func applyReuseFromViewer(_ item: MediaLibraryItem) {
        draft = MediaStudioLogic.draftFromItem(draft: draft, item: item, intent: .reuse)
        maskPreviewData = nil
        viewerItemId = nil
    }

    /// Deletes an item from the fullscreen viewer and dismisses immediately (`MobileMediaStudioScreen.tsx:357-360`).
    @discardableResult
    public func deleteFromViewer(_ item: MediaLibraryItem) -> Task<Void, Never> {
        viewerItemId = nil
        return Task { @MainActor [weak self] in
            await self?.remove(itemId: item.id)
        }
    }

    public func applyStarterPrompt(_ prompt: String) {
        capsuleHint = nil
        draft.prompt = prompt
    }

    public func dispose() {
        disposed = true
        listTask?.cancel()
        capabilitiesTask?.cancel()
        for task in generationTasks.values { task.cancel() }
        generationTasks.removeAll()
        let now = nowProvider()
        for rustID in rustJobIDByLocalID.values { try? rustStore.cancelJob(jobID: rustID, nowMs: now) }
        rustJobIDByLocalID.removeAll()
        for task in uploadTasks.values { task.cancel() }
        uploadTasks.removeAll()
    }

    private func pinImplicitModelBeforeCapabilitiesChange(previous: MediaCapabilitiesResponse?) {
        guard let previous, draft.modelId == nil else { return }
        if let active = MediaStudioLogic.resolveModel(capabilities: previous, draft: draft) {
            draft.provider = active.provider
            draft.modelId = active.modelId
        }
    }

    private static func isNotAttached(_ error: GoatCoreError) -> Bool {
        if case .coreBindingNotAttached = error { return true }
        return false
    }
}
