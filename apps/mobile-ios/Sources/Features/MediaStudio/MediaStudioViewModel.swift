import Foundation
import Observation

/// Observable MainActor ViewModel for the GOAT 2 Native iOS Media Studio surface.
@Observable
@MainActor
public final class MediaStudioViewModel {
    public let client: any MediaStudioClientProtocol
    private let nowProvider: @Sendable () -> UInt64

    public private(set) var loadState: MediaStudioLoadState = .idle
    public private(set) var assets: [MediaAsset] = []
    public private(set) var jobs: [MediaGenerationJob] = []
    public private(set) var cacheStats: MediaPreviewCacheStats = MediaPreviewCacheStats()

    public var filter: MediaGalleryFilter = MediaGalleryFilter()
    public var selectedAssetForPreview: MediaAsset?

    public var isGenerateSheetPresented: Bool = false
    public var generationDraft: MediaGenerationDraft = MediaGenerationDraft()
    public private(set) var isSubmittingJob: Bool = false
    public private(set) var generationErrorMessage: String?

    public private(set) var deleteConfirmation: MediaDeleteConfirmationState = .none
    public private(set) var lastDeletePlan: MediaDeletePlan?
    public private(set) var actionBanner: MediaStudioActionBanner?
    public private(set) var lastError: MediaStudioDomainError?

    private var loadGeneration: UInt64 = 0
    private var activeLoadTask: Task<Void, Never>?
    private var stableLoadStateBeforeLoading: MediaStudioLoadState = .idle
    /// Monotonic epoch incremented on preview switches, filter changes, and catalog invalidations
    /// so SwiftUI confirmationDialog dismissal never races a confirmed delete while stale targets fail closed.
    public private(set) var deleteConfirmationEpoch: UInt64 = 0

    public init(
        client: any MediaStudioClientProtocol,
        nowProvider: @escaping @Sendable () -> UInt64 = { UInt64(Date().timeIntervalSince1970 * 1000) }
    ) {
        self.client = client
        self.nowProvider = nowProvider
    }

    public var activeJobs: [MediaGenerationJob] {
        jobs.filter { !$0.status.isTerminal }
    }

    public var filteredAssets: [MediaAsset] {
        assets.filter { filter.matches($0) }
    }

    public var isEmptyAfterLoad: Bool {
        if case .loaded = loadState {
            return filteredAssets.isEmpty && activeJobs.isEmpty
        }
        return false
    }

    /// Cancels any in-flight search/filter load task and schedules a fresh load for the current filter.
    public func scheduleFilterLoad() {
        cancelStalePendingDeleteConfirmation()
        activeLoadTask?.cancel()
        activeLoadTask = Task { [weak self] in
            await self?.load()
        }
    }

    /// Cancels any in-flight load task so stale responses are dropped and restores a stable loadState.
    public func cancelPendingLoads() {
        loadGeneration &+= 1
        activeLoadTask?.cancel()
        activeLoadTask = nil
        if case .loading = loadState {
            loadState = stableLoadStateBeforeLoading
        }
    }

    public func load() async {
        guard !Task.isCancelled else { return }
        loadGeneration &+= 1
        let expectedGen = loadGeneration
        let requestedFilter = filter
        if case .loading = loadState {
            // Preserve the last non-loading state captured before overlapping loads started.
        } else {
            stableLoadStateBeforeLoading = loadState
        }
        loadState = .loading
        lastError = nil
        do {
            let snapshot = try await client.loadSnapshot(filter: requestedFilter)
            guard !Task.isCancelled, expectedGen == loadGeneration else {
                if expectedGen == loadGeneration, case .loading = loadState {
                    loadState = stableLoadStateBeforeLoading
                }
                return
            }
            assets = snapshot.assets
            jobs = snapshot.jobs
            cacheStats = snapshot.cacheStats
            if let openId = selectedAssetForPreview?.assetId {
                selectedAssetForPreview = snapshot.assets.first(where: { $0.assetId == openId })
            }
            if case .pending(let pending) = deleteConfirmation {
                let stillPresent = snapshot.assets.contains(where: { $0.assetId == pending.assetId })
                let previewStillMatches = selectedAssetForPreview == nil
                    || selectedAssetForPreview?.assetId == pending.assetId
                if !stillPresent || !previewStillMatches {
                    deleteConfirmationEpoch &+= 1
                    deleteConfirmation = .none
                }
            }
            stableLoadStateBeforeLoading = .loaded
            loadState = .loaded
        } catch is CancellationError {
            if expectedGen == loadGeneration, case .loading = loadState {
                loadState = stableLoadStateBeforeLoading
            }
            return
        } catch let error as MediaStudioDomainError {
            guard !Task.isCancelled, expectedGen == loadGeneration else {
                if expectedGen == loadGeneration, case .loading = loadState {
                    loadState = stableLoadStateBeforeLoading
                }
                return
            }
            handleDomainError(error, updateLoadState: true)
            stableLoadStateBeforeLoading = loadState
        } catch {
            guard !Task.isCancelled, expectedGen == loadGeneration else {
                if expectedGen == loadGeneration, case .loading = loadState {
                    loadState = stableLoadStateBeforeLoading
                }
                return
            }
            loadState = .failed(error.localizedDescription)
            stableLoadStateBeforeLoading = loadState
        }
    }

    public func applyFilter(_ nextFilter: MediaGalleryFilter? = nil) async {
        if let nextFilter {
            filter = nextFilter
        }
        cancelStalePendingDeleteConfirmation()
        activeLoadTask?.cancel()
        activeLoadTask = nil
        await load()
    }

    public func setKindFilter(_ kind: MediaAssetKind?) async {
        filter.kind = kind
        cancelStalePendingDeleteConfirmation()
        activeLoadTask?.cancel()
        activeLoadTask = nil
        await load()
    }

    public func setSourceFilter(_ source: MediaAssetSource?) async {
        filter.source = source
        cancelStalePendingDeleteConfirmation()
        activeLoadTask?.cancel()
        activeLoadTask = nil
        await load()
    }

    public func setSearchQuery(_ query: String) async {
        filter.query = query
        cancelStalePendingDeleteConfirmation()
        activeLoadTask?.cancel()
        activeLoadTask = nil
        await load()
    }

    public func clearFilters() async {
        filter = MediaGalleryFilter()
        cancelStalePendingDeleteConfirmation()
        activeLoadTask?.cancel()
        activeLoadTask = nil
        await load()
    }

    public func openPreview(for asset: MediaAsset) {
        if selectedAssetForPreview?.assetId != asset.assetId {
            deleteConfirmationEpoch &+= 1
        }
        selectedAssetForPreview = asset
        switch deleteConfirmation {
        case .deleted:
            deleteConfirmation = .none
        case .pending(let pending) where pending.assetId != asset.assetId:
            deleteConfirmation = .none
        case .none, .pending, .deleting:
            break
        }
    }

    public func closePreview() {
        deleteConfirmationEpoch &+= 1
        selectedAssetForPreview = nil
        if case .pending = deleteConfirmation {
            deleteConfirmation = .none
        }
    }

    public func openGenerateSheet() {
        generationErrorMessage = nil
        isGenerateSheetPresented = true
    }

    public func closeGenerateSheet() {
        isGenerateSheetPresented = false
        generationErrorMessage = nil
    }

    @discardableResult
    public func enqueueGeneration() async -> MediaGenerationJob? {
        generationErrorMessage = nil
        lastError = nil
        isSubmittingJob = true
        defer { isSubmittingJob = false }

        do {
            let job = try await client.enqueueGenerationJob(
                provider: generationDraft.provider,
                modelId: generationDraft.modelId,
                kind: generationDraft.kind,
                aspectRatio: generationDraft.aspectRatio,
                prompt: generationDraft.prompt,
                nowMs: nowProvider()
            )
            upsertLocalJob(job)
            generationDraft.prompt = ""
            isGenerateSheetPresented = false
            actionBanner = MediaStudioActionBanner(
                message: "Queued \(job.kind.label.lowercased()) generation (\(job.aspectRatio)).",
                tone: .success
            )
            return job
        } catch is CancellationError {
            return nil
        } catch let error as MediaStudioDomainError {
            generationErrorMessage = error.localizedDescription
            handleDomainError(error, updateLoadState: isOfflineError(error))
            return nil
        } catch {
            generationErrorMessage = error.localizedDescription
            actionBanner = MediaStudioActionBanner(message: error.localizedDescription, tone: .danger)
            return nil
        }
    }

    @discardableResult
    public func updateJobProgress(
        jobId: String,
        nextStatus: MediaJobStatus,
        progressPercent: Int,
        outputAssetId: String? = nil,
        errorMessage: String? = nil
    ) async -> MediaGenerationJob? {
        lastError = nil
        do {
            let updated = try await client.updateJobProgress(
                jobId: jobId,
                nextStatus: nextStatus,
                progressPercent: progressPercent,
                outputAssetId: outputAssetId,
                errorMessage: errorMessage,
                nowMs: nowProvider()
            )
            guard !Task.isCancelled else { return nil }
            upsertLocalJob(updated)
            if updated.status == .completed {
                actionBanner = MediaStudioActionBanner(
                    message: "Generation job \(updated.jobId) completed.",
                    tone: .success
                )
            } else if updated.status == .failed {
                actionBanner = MediaStudioActionBanner(
                    message: updated.errorMessage ?? "Generation job \(updated.jobId) failed.",
                    tone: .danger
                )
            } else if updated.status == .cancelled {
                actionBanner = MediaStudioActionBanner(
                    message: "Cancelled job \(updated.jobId).",
                    tone: .neutral
                )
            }
            return updated
        } catch is CancellationError {
            return nil
        } catch let error as MediaStudioDomainError {
            handleDomainError(error, updateLoadState: isOfflineError(error))
            return nil
        } catch {
            actionBanner = MediaStudioActionBanner(message: error.localizedDescription, tone: .danger)
            return nil
        }
    }

    @discardableResult
    public func cancelJob(jobId: String) async -> MediaGenerationJob? {
        let currentProgress = jobs.first(where: { $0.jobId == jobId })?.progressPercent ?? 0
        return await updateJobProgress(
            jobId: jobId,
            nextStatus: .cancelled,
            progressPercent: currentProgress,
            outputAssetId: nil,
            errorMessage: nil
        )
    }

    @discardableResult
    public func exportAsset(assetId: String, destination: String = "Photos Library") async -> MediaAsset? {
        lastError = nil
        let trimmedDestination = destination.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedDestination.isEmpty {
            updateLocalAssetExportState(assetId: assetId, state: .exporting(destination: trimmedDestination))
        }
        do {
            let updated = try await client.exportAsset(assetId: assetId, destination: destination)
            guard !Task.isCancelled else { return nil }
            replaceLocalAsset(updated)
            switch updated.exportState {
            case .exported(let dest):
                actionBanner = MediaStudioActionBanner(message: "Exported to \(dest).", tone: .success)
            case .failed(let reason):
                actionBanner = MediaStudioActionBanner(message: "Export failed: \(reason)", tone: .danger)
            case .exporting(let dest):
                actionBanner = MediaStudioActionBanner(message: "Exporting to \(dest)...", tone: .neutral)
            case .idle:
                break
            }
            return updated
        } catch is CancellationError {
            return nil
        } catch let error as MediaStudioDomainError {
            updateLocalAssetExportState(assetId: assetId, state: .failed(reason: error.localizedDescription))
            handleDomainError(error, updateLoadState: isOfflineError(error))
            return nil
        } catch {
            updateLocalAssetExportState(assetId: assetId, state: .failed(reason: error.localizedDescription))
            actionBanner = MediaStudioActionBanner(message: error.localizedDescription, tone: .danger)
            return nil
        }
    }

    public func requestDeleteConfirmation(for asset: MediaAsset) {
        guard assets.contains(where: { $0.assetId == asset.assetId }) else {
            deleteConfirmationEpoch &+= 1
            deleteConfirmation = .none
            actionBanner = MediaStudioActionBanner(
                message: "Asset \(asset.assetId) is no longer available in the current gallery.",
                tone: .warning
            )
            return
        }
        if let preview = selectedAssetForPreview, preview.assetId != asset.assetId {
            deleteConfirmationEpoch &+= 1
            deleteConfirmation = .none
            return
        }
        deleteConfirmationEpoch &+= 1
        deleteConfirmation = .pending(asset)
    }

    public func cancelDeleteConfirmation() {
        if case .pending = deleteConfirmation {
            deleteConfirmation = .none
        }
    }

    /// Confirms deletion bound strictly to the pending asset's immutable ID (and optional `expectedAssetId`).
    /// Accepts an optional synchronously captured `(asset, epoch)` so SwiftUI dialog dismissal cannot race a confirmed tap,
    /// while always rejecting stale epochs and failing closed on any preview switch, filter change, or catalog reload.
    @discardableResult
    public func confirmDeleteAsset(
        expectedAssetId: String? = nil,
        capturedAsset: MediaAsset? = nil,
        confirmationEpoch: UInt64? = nil
    ) async -> MediaDeletePlan? {
        if let confirmationEpoch, confirmationEpoch != deleteConfirmationEpoch {
            actionBanner = MediaStudioActionBanner(
                message: "Delete cancelled because the confirmation expired.",
                tone: .warning
            )
            return nil
        }
        let asset: MediaAsset
        if case .pending(let pending) = deleteConfirmation {
            asset = pending
        } else if let capturedAsset,
                  let confirmationEpoch,
                  confirmationEpoch == deleteConfirmationEpoch
        {
            asset = capturedAsset
        } else {
            return nil
        }

        let targetId = asset.assetId
        if let expectedAssetId, expectedAssetId != targetId {
            deleteConfirmationEpoch &+= 1
            deleteConfirmation = .none
            actionBanner = MediaStudioActionBanner(
                message: "Delete cancelled because the selected asset changed.",
                tone: .warning
            )
            return nil
        }
        let stillInCatalog = assets.contains(where: { $0.assetId == targetId })
        let stillMatchesFilter = filter.matches(asset)
        let previewMatches = selectedAssetForPreview == nil || selectedAssetForPreview?.assetId == targetId
        guard stillInCatalog, stillMatchesFilter, previewMatches else {
            deleteConfirmationEpoch &+= 1
            deleteConfirmation = .none
            actionBanner = MediaStudioActionBanner(
                message: "Delete cancelled because the gallery selection or active filter changed.",
                tone: .warning
            )
            return nil
        }

        lastError = nil
        deleteConfirmationEpoch &+= 1
        deleteConfirmation = .deleting(assetId: targetId)
        do {
            let plan = try await client.deleteAsset(assetId: targetId)
            guard !Task.isCancelled else {
                deleteConfirmation = .none
                return nil
            }
            assets.removeAll { $0.assetId == targetId }
            if selectedAssetForPreview?.assetId == targetId {
                selectedAssetForPreview = nil
            }
            cacheStats = try await client.previewCacheStats()
            lastDeletePlan = plan
            deleteConfirmation = .deleted(plan)
            let suffix = plan.evictedLocalPath != nil ? " and cleared local preview cache." : "."
            actionBanner = MediaStudioActionBanner(
                message: "Deleted asset \(targetId)\(suffix)",
                tone: .neutral
            )
            return plan
        } catch is CancellationError {
            deleteConfirmation = .none
            return nil
        } catch let error as MediaStudioDomainError {
            deleteConfirmation = .none
            handleDomainError(error, updateLoadState: isOfflineError(error))
            return nil
        } catch {
            deleteConfirmation = .none
            actionBanner = MediaStudioActionBanner(message: error.localizedDescription, tone: .danger)
            return nil
        }
    }

    private func cancelStalePendingDeleteConfirmation() {
        // Always bump epoch on filter changes even if dialog dismissal already cleared `.pending`.
        deleteConfirmationEpoch &+= 1
        if case .pending = deleteConfirmation {
            deleteConfirmation = .none
        }
    }

    public func dismissBanner() {
        actionBanner = nil
    }

    private func upsertLocalJob(_ job: MediaGenerationJob) {
        if let index = jobs.firstIndex(where: { $0.jobId == job.jobId }) {
            jobs[index] = job
        } else {
            jobs.append(job)
        }
        jobs.sort { lhs, rhs in
            if lhs.createdAtMs != rhs.createdAtMs {
                return lhs.createdAtMs < rhs.createdAtMs
            }
            return lhs.jobId < rhs.jobId
        }
    }

    private func replaceLocalAsset(_ asset: MediaAsset) {
        if let index = assets.firstIndex(where: { $0.assetId == asset.assetId }) {
            assets[index] = asset
        }
        if selectedAssetForPreview?.assetId == asset.assetId {
            selectedAssetForPreview = asset
        }
    }

    private func updateLocalAssetExportState(assetId: String, state: MediaExportState) {
        if let index = assets.firstIndex(where: { $0.assetId == assetId }) {
            assets[index].exportState = state
        }
        if var preview = selectedAssetForPreview, preview.assetId == assetId {
            preview.exportState = state
            selectedAssetForPreview = preview
        }
    }

    private func isOfflineError(_ error: MediaStudioDomainError) -> Bool {
        if case .offline = error { return true }
        return false
    }

    private func handleDomainError(_ error: MediaStudioDomainError, updateLoadState: Bool) {
        lastError = error
        if case .offline(let reason) = error {
            if updateLoadState {
                loadState = .offline(reason)
            }
            actionBanner = MediaStudioActionBanner(message: reason, tone: .warning)
        } else {
            if updateLoadState {
                loadState = .failed(error.localizedDescription)
            }
            actionBanner = MediaStudioActionBanner(message: error.localizedDescription, tone: .danger)
        }
    }
}
