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

    public func load() async {
        loadState = .loading
        lastError = nil
        do {
            let snapshot = try await client.loadSnapshot(filter: filter)
            assets = snapshot.assets
            jobs = snapshot.jobs
            cacheStats = snapshot.cacheStats
            if let openId = selectedAssetForPreview?.assetId {
                selectedAssetForPreview = snapshot.assets.first(where: { $0.assetId == openId })
            }
            loadState = .loaded
        } catch let error as MediaStudioDomainError {
            handleDomainError(error, updateLoadState: true)
        } catch {
            loadState = .failed(error.localizedDescription)
        }
    }

    public func applyFilter(_ nextFilter: MediaGalleryFilter? = nil) async {
        if let nextFilter {
            filter = nextFilter
        }
        await load()
    }

    public func setKindFilter(_ kind: MediaAssetKind?) async {
        filter.kind = kind
        await load()
    }

    public func setSourceFilter(_ source: MediaAssetSource?) async {
        filter.source = source
        await load()
    }

    public func setSearchQuery(_ query: String) async {
        filter.query = query
        await load()
    }

    public func clearFilters() async {
        filter = MediaGalleryFilter()
        await load()
    }

    public func openPreview(for asset: MediaAsset) {
        selectedAssetForPreview = asset
        if case .deleted = deleteConfirmation {
            deleteConfirmation = .none
        }
    }

    public func closePreview() {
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
        deleteConfirmation = .pending(asset)
    }

    public func cancelDeleteConfirmation() {
        if case .pending = deleteConfirmation {
            deleteConfirmation = .none
        }
    }

    @discardableResult
    public func confirmDeleteAsset() async -> MediaDeletePlan? {
        guard case .pending(let asset) = deleteConfirmation else {
            return nil
        }
        lastError = nil
        deleteConfirmation = .deleting(assetId: asset.assetId)
        do {
            let plan = try await client.deleteAsset(assetId: asset.assetId)
            assets.removeAll { $0.assetId == asset.assetId }
            if selectedAssetForPreview?.assetId == asset.assetId {
                selectedAssetForPreview = nil
            }
            cacheStats = try await client.previewCacheStats()
            lastDeletePlan = plan
            deleteConfirmation = .deleted(plan)
            let suffix = plan.evictedLocalPath != nil ? " and cleared local preview cache." : "."
            actionBanner = MediaStudioActionBanner(
                message: "Deleted asset \(asset.assetId)\(suffix)",
                tone: .neutral
            )
            return plan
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
