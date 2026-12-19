import Foundation
import Observation

/// Presentation ViewModel for Native iOS Artifacts Browser & Versioned Viewer.
///
/// Enforces:
/// - Deterministic search & kind filtering with Pinned/Recent grouping (`GoatArtifactCatalogFilter`).
/// - Generation-stamped, cancellation-safe async catalog & version loading (no stale overwrite;
///   cancelled loads cleanly recover to `.idle` / `isLoadingArtifactDetail = false`).
/// - Mutation epoch invalidation so in-flight reads never revert a rename or resurrect a deletion.
/// - Strict two-step delete confirmation pinned to the confirmed `latestVersion` (with synchronous
///   capture helper `takePendingDeleteForConfirmation()` for SwiftUI `.confirmationDialog` dismissal).
/// - Write gating when detail is offline/failed (`canMutateSelectedArtifact`) and zero swallowed errors.
@Observable
@MainActor
public final class ArtifactsViewModel {
    private let service: any GoatArtifactsServiceProtocol
    private let nowProvider: @Sendable () -> Date

    public let machineName: String

    // MARK: - Catalog State

    public private(set) var loadState: GoatArtifactLoadState = .idle
    public private(set) var artifacts: [GoatArtifactRecord] = []
    public private(set) var sourceState: GoatArtifactSourceState = .live
    public var searchQuery: String = ""
    public var isSearchPresented: Bool = false
    public var selectedKind: GoatArtifactKindFilter = .all

    // MARK: - Viewer & Mutation State

    public private(set) var selectedArtifact: GoatArtifactRecord?
    public private(set) var detailSource: GoatArtifactSourceState = .live
    public private(set) var isLoadingArtifactDetail: Bool = false
    public private(set) var viewerErrorMessage: String?
    public var viewerTab: GoatArtifactViewerTab = .preview

    public private(set) var isMutating: Bool = false
    public private(set) var actionErrorMessage: String?
    public private(set) var statusBannerMessage: String?
    public private(set) var activeConflict: GoatArtifactConflict?
    public private(set) var pendingDeleteArtifact: GoatArtifactRecord?

    // MARK: - Concurrency & Confirmation Guards

    private var listGeneration: UInt64 = 0
    private var detailGeneration: UInt64 = 0
    private var conflictEpoch: UInt64 = 0
    private var activeConflictFetchEpoch: UInt64?
    private var inFlightDetailArtifactID: String?
    private var hasLoadedCatalogOnce: Bool = false
    private var capturedDeleteSnapshot: GoatArtifactRecord?

    public init(
        service: any GoatArtifactsServiceProtocol = PreviewGoatArtifactsService(),
        machineName: String = "mac-studio",
        initialArtifacts: [GoatArtifactRecord]? = nil,
        initialSelectedArtifact: GoatArtifactRecord? = nil,
        initialViewerTab: GoatArtifactViewerTab = .preview,
        nowProvider: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.service = service
        self.machineName = machineName
        self.nowProvider = nowProvider
        self.viewerTab = initialViewerTab
        if let initialArtifacts {
            self.artifacts = initialArtifacts
            self.loadState = .loaded
            self.hasLoadedCatalogOnce = true
        }
        if let initialSelectedArtifact {
            self.selectedArtifact = initialSelectedArtifact
            self.detailSource = .live
        }
    }

    // MARK: - Derived Catalog Queries

    public var referenceDate: Date {
        nowProvider()
    }

    public var groups: GoatArtifactListGroups {
        GoatArtifactCatalogFilter.group(
            records: artifacts,
            query: searchQuery,
            kind: selectedKind
        )
    }

    public var filteredArtifacts: [GoatArtifactRecord] {
        groups.allItems
    }

    public var hasActiveFilters: Bool {
        !searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || selectedKind != .all
    }

    /// Mirrors RN `writable = connected && detailSource.kind === "live"` (`ArtifactsBrowser.tsx:562`).
    public var canMutateSelectedArtifact: Bool {
        selectedArtifact != nil
            && !isMutating
            && activeConflictFetchEpoch == nil
            && !isLoadingArtifactDetail
            && detailSource == .live
            && viewerErrorMessage == nil
    }

    public func count(for filter: GoatArtifactKindFilter) -> Int {
        guard let kind = filter.artifactKind else {
            return artifacts.count
        }
        return artifacts.filter { $0.kind == kind }.count
    }

    public func toggleSearchPresentation() {
        isSearchPresented.toggle()
        if !isSearchPresented {
            searchQuery = ""
        }
    }

    public func clearFilters() {
        searchQuery = ""
        selectedKind = .all
    }

    public func dismissActionError() {
        actionErrorMessage = nil
    }

    public func dismissStatusBanner() {
        statusBannerMessage = nil
    }

    public func dismissConflict() {
        conflictEpoch &+= 1
        activeConflictFetchEpoch = nil
        activeConflict = nil
    }

    // MARK: - Cancellation-Safe Catalog Loading

    public func loadArtifacts() async {
        listGeneration &+= 1
        let generation = listGeneration
        if !hasLoadedCatalogOnce && artifacts.isEmpty {
            loadState = .loading
        }
        actionErrorMessage = nil

        do {
            let fetched = try await service.listArtifacts()
            guard generation == listGeneration, !Task.isCancelled else {
                recoverCancelledListLoadIfCurrent(generation: generation)
                return
            }
            artifacts = fetched
            sourceState = .live
            hasLoadedCatalogOnce = true
            loadState = .loaded
            syncSelectedFromCatalogIfPresent()
        } catch is CancellationError {
            recoverCancelledListLoadIfCurrent(generation: generation)
            return
        } catch {
            guard generation == listGeneration, !Task.isCancelled else {
                recoverCancelledListLoadIfCurrent(generation: generation)
                return
            }
            if !hasLoadedCatalogOnce && artifacts.isEmpty {
                loadState = .failed(error.localizedDescription)
            } else {
                sourceState = .cached(savedAt: nowProvider())
                actionErrorMessage = error.localizedDescription
            }
        }
    }

    public func refreshArtifacts() async {
        await loadArtifacts()
    }

    // MARK: - Cancellation-Safe Viewer & Version Switching

    public func openArtifact(_ record: GoatArtifactRecord, version: Int? = nil) async {
        detailGeneration &+= 1
        conflictEpoch &+= 1
        activeConflictFetchEpoch = nil
        let generation = detailGeneration
        inFlightDetailArtifactID = record.id
        viewerErrorMessage = nil
        actionErrorMessage = nil
        if activeConflict?.id != record.id {
            activeConflict = nil
        }

        let targetVersion = version ?? record.latestVersion
        selectedArtifact = record.withSelectedVersion(targetVersion)
        detailSource = .cached(savedAt: nowProvider())
        viewerTab = record.kind.defaultViewerMode == .source ? .source : .preview
        isLoadingArtifactDetail = true

        do {
            let fetched = try await service.fetchArtifact(id: record.id, version: version)
            guard generation == detailGeneration, !Task.isCancelled else {
                recoverCancelledDetailLoadIfCurrent(generation: generation)
                return
            }
            inFlightDetailArtifactID = nil
            isLoadingArtifactDetail = false
            detailSource = .live
            selectedArtifact = fetched
            upsertInCatalog(fetched)
        } catch is CancellationError {
            recoverCancelledDetailLoadIfCurrent(generation: generation)
            return
        } catch {
            guard generation == detailGeneration, !Task.isCancelled else {
                recoverCancelledDetailLoadIfCurrent(generation: generation)
                return
            }
            inFlightDetailArtifactID = nil
            isLoadingArtifactDetail = false
            detailSource = selectedArtifact?.resolvedContent.isEmpty == false
                ? .cached(savedAt: nowProvider())
                : .unavailable
            viewerErrorMessage = error.localizedDescription
        }
    }

    public func closeViewer() {
        detailGeneration &+= 1
        conflictEpoch &+= 1
        activeConflictFetchEpoch = nil
        inFlightDetailArtifactID = nil
        isLoadingArtifactDetail = false
        viewerErrorMessage = nil
        actionErrorMessage = nil
        activeConflict = nil
        pendingDeleteArtifact = nil
        capturedDeleteSnapshot = nil
        selectedArtifact = nil
    }

    public func selectVersion(_ targetVersion: Int) async {
        guard let current = selectedArtifact else { return }
        detailGeneration &+= 1
        conflictEpoch &+= 1
        activeConflictFetchEpoch = nil
        let generation = detailGeneration
        inFlightDetailArtifactID = current.id
        viewerErrorMessage = nil
        actionErrorMessage = nil

        // Optimistically display cached version snapshot while fetching live payload
        selectedArtifact = current.withSelectedVersion(targetVersion)
        detailSource = .cached(savedAt: nowProvider())
        isLoadingArtifactDetail = true

        do {
            let fetched = try await service.fetchArtifact(id: current.id, version: targetVersion)
            guard generation == detailGeneration, !Task.isCancelled else {
                recoverCancelledDetailLoadIfCurrent(generation: generation)
                return
            }
            inFlightDetailArtifactID = nil
            isLoadingArtifactDetail = false
            detailSource = .live
            selectedArtifact = fetched
            upsertInCatalog(fetched)
        } catch is CancellationError {
            recoverCancelledDetailLoadIfCurrent(generation: generation)
            return
        } catch {
            guard generation == detailGeneration, !Task.isCancelled else {
                recoverCancelledDetailLoadIfCurrent(generation: generation)
                return
            }
            inFlightDetailArtifactID = nil
            isLoadingArtifactDetail = false
            detailSource = selectedArtifact?.resolvedContent.isEmpty == false
                ? .cached(savedAt: nowProvider())
                : .unavailable
            viewerErrorMessage = error.localizedDescription
        }
    }

    // MARK: - Optimistic Rename & Conflict Recovery

    @discardableResult
    public func renameSelectedArtifact(to rawTitle: String) async -> Bool {
        guard let target = selectedArtifact, canMutateSelectedArtifact else {
            if let error = viewerErrorMessage {
                actionErrorMessage = error
            }
            return false
        }
        return await renameArtifact(id: target.id, to: rawTitle)
    }

    @discardableResult
    public func renameArtifact(id: String, to rawTitle: String) async -> Bool {
        guard let validTitle = GoatArtifactTitleValidation.validatedTitle(from: rawTitle) else {
            actionErrorMessage = GoatArtifactTitleValidation.validationErrorMessage
            return false
        }
        guard let previous = record(forID: id) else {
            actionErrorMessage = GoatArtifactsServiceError.notFound(artifactId: id).localizedDescription
            return false
        }

        // Invalidate stale reads scoped to this artifact so unrelated detail loads are never disturbed
        invalidateReads(forID: id)
        let expectedVersion = previous.latestVersion
        isMutating = true
        actionErrorMessage = nil
        activeConflict = nil

        // Optimistic title update before awaiting host confirmation
        var optimistic = previous
        optimistic.title = validTitle
        applyRecordUpdate(optimistic)

        do {
            let updated = try await service.renameArtifact(
                id: id,
                newTitle: validTitle,
                expectedVersion: expectedVersion
            )
            invalidateReads(forID: id)
            isMutating = false
            applyRecordUpdate(updated.withSelectedVersion(selectedArtifact?.id == id ? selectedArtifact?.version ?? updated.version : updated.version))
            statusBannerMessage = "Renamed to \(updated.title)"
            return true
        } catch let error as GoatArtifactsServiceError {
            invalidateReads(forID: id)
            isMutating = false
            handleMutationError(
                error,
                rollbackTo: previous,
                operation: .rename(attemptedTitle: validTitle)
            )
            return false
        } catch {
            invalidateReads(forID: id)
            isMutating = false
            applyRecordUpdate(previous)
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    // MARK: - Strict Two-Step Delete Confirmation Guard

    /// Stage a specific artifact snapshot (capturing its `latestVersion`) for deletion.
    /// Does NOT invoke the service until `confirmDelete()` is called.
    public func requestDelete(_ artifact: GoatArtifactRecord) {
        actionErrorMessage = nil
        capturedDeleteSnapshot = nil
        pendingDeleteArtifact = artifact
    }

    /// Cancel a staged delete request without invoking the service.
    /// Does not disturb a snapshot already synchronously claimed via `takePendingDeleteForConfirmation()`.
    public func cancelDelete() {
        pendingDeleteArtifact = nil
    }

    /// Synchronously captures and consumes `pendingDeleteArtifact` inside a SwiftUI `.confirmationDialog`
    /// button action before the async `Task` begins, preventing dialog dismissal from racing `confirmDelete`.
    public func takePendingDeleteForConfirmation() -> GoatArtifactRecord? {
        guard let staged = pendingDeleteArtifact else { return nil }
        pendingDeleteArtifact = nil
        capturedDeleteSnapshot = staged
        return staged
    }

    /// Execute deletion ONLY for an explicitly staged (or synchronously captured) artifact,
    /// always sending the exact `latestVersion` the user confirmed (never silently advancing to a newer version).
    @discardableResult
    public func confirmDelete(captured: GoatArtifactRecord? = nil) async -> Bool {
        let staged: GoatArtifactRecord
        if let captured {
            guard let expectedCaptured = capturedDeleteSnapshot,
                  expectedCaptured.id == captured.id,
                  expectedCaptured.latestVersion == captured.latestVersion else {
                return false
            }
            capturedDeleteSnapshot = nil
            staged = expectedCaptured
        } else if let pending = pendingDeleteArtifact {
            pendingDeleteArtifact = nil
            staged = pending
        } else {
            return false
        }

        // Always send the exact version the user approved at `requestDelete` time.
        let confirmedVersion = staged.latestVersion
        let currentLocalRecord = record(forID: staged.id) ?? staged
        let wasSelected = selectedArtifact?.id == staged.id

        // Invalidate stale reads scoped to this artifact so unrelated detail loads stay intact.
        invalidateReads(forID: staged.id)
        isMutating = true
        actionErrorMessage = nil
        activeConflict = nil

        // Optimistic surgical removal from catalog
        artifacts.removeAll { $0.id == staged.id }

        do {
            try await service.deleteArtifact(id: staged.id, expectedVersion: confirmedVersion)
            // Re-remove in case an interleaved refresh completed while deletion was in flight.
            artifacts.removeAll { $0.id == staged.id }
            invalidateReads(forID: staged.id)
            isMutating = false
            if selectedArtifact?.id == staged.id {
                selectedArtifact = nil
            }
            statusBannerMessage = "Artifact deleted"
            return true
        } catch let error as GoatArtifactsServiceError {
            invalidateReads(forID: staged.id)
            isMutating = false
            // Surgical rollback: re-insert only this record and restore selection only if untouched
            let rollbackRecord: GoatArtifactRecord
            if case .versionConflict(_, _, let latestRecord) = error {
                rollbackRecord = latestRecord ?? currentLocalRecord
            } else {
                rollbackRecord = currentLocalRecord
            }
            upsertInCatalog(rollbackRecord)
            if wasSelected && (selectedArtifact == nil || selectedArtifact?.id == staged.id) {
                selectedArtifact = rollbackRecord
            }
            handleMutationError(error, rollbackTo: rollbackRecord, operation: .delete)
            return false
        } catch {
            invalidateReads(forID: staged.id)
            isMutating = false
            upsertInCatalog(currentLocalRecord)
            if wasSelected && (selectedArtifact == nil || selectedArtifact?.id == staged.id) {
                selectedArtifact = currentLocalRecord
            }
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    // MARK: - Pin, Star & Restore Version

    @discardableResult
    public func togglePin(forVersion version: Int) async -> Bool {
        guard let current = selectedArtifact, canMutateSelectedArtifact else { return false }
        let currentlyPinned = current.versionHistory.first(where: { $0.version == version })?.isPinned ?? false
        let nextPinned = !currentlyPinned

        invalidateReads(forID: current.id)
        isMutating = true
        actionErrorMessage = nil

        do {
            let updated = try await service.setVersionPinned(
                id: current.id,
                version: version,
                pinned: nextPinned
            )
            invalidateReads(forID: current.id)
            isMutating = false
            applyRecordUpdate(updated.withSelectedVersion(current.version))
            statusBannerMessage = nextPinned ? "Pinned v\(version)" : "Unpinned v\(version)"
            return true
        } catch {
            invalidateReads(forID: current.id)
            isMutating = false
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    @discardableResult
    public func toggleStarredSelectedArtifact() async -> Bool {
        guard let current = selectedArtifact, canMutateSelectedArtifact else { return false }
        let nextStarred = !current.isStarred

        invalidateReads(forID: current.id)
        isMutating = true
        actionErrorMessage = nil

        do {
            let updated = try await service.setStarred(id: current.id, starred: nextStarred)
            invalidateReads(forID: current.id)
            isMutating = false
            applyRecordUpdate(updated.withSelectedVersion(current.version))
            statusBannerMessage = nextStarred ? "Starred artifact" : "Removed star"
            return true
        } catch {
            invalidateReads(forID: current.id)
            isMutating = false
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    @discardableResult
    public func restoreSelectedVersion() async -> Bool {
        guard let current = selectedArtifact, !current.isViewingLatest, canMutateSelectedArtifact else { return false }
        let targetVersion = current.version
        let expectedVersion = current.latestVersion

        invalidateReads(forID: current.id)
        isMutating = true
        actionErrorMessage = nil
        activeConflict = nil

        do {
            let restored = try await service.restoreVersion(
                id: current.id,
                version: targetVersion,
                expectedVersion: expectedVersion
            )
            invalidateReads(forID: current.id)
            isMutating = false
            applyRecordUpdate(restored)
            statusBannerMessage = "Restored v\(targetVersion) as v\(restored.latestVersion)"
            return true
        } catch let error as GoatArtifactsServiceError {
            invalidateReads(forID: current.id)
            isMutating = false
            handleMutationError(
                error,
                rollbackTo: current,
                operation: .restore(targetVersion: targetVersion)
            )
            return false
        } catch {
            invalidateReads(forID: current.id)
            isMutating = false
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    // MARK: - Conflict Recovery (Scoped to Conflicted Artifact, Zero Swallowed Errors)

    /// Reloads the authoritative server record for the conflicted artifact.
    /// Surfaces fetch errors explicitly, guards against stale resumptions across `await`,
    /// and never touches an unrelated currently selected artifact.
    @discardableResult
    public func reloadAfterConflict() async -> Bool {
        guard let conflict = activeConflict, !isMutating, activeConflictFetchEpoch == nil else { return false }
        conflictEpoch &+= 1
        let epoch = conflictEpoch
        activeConflictFetchEpoch = epoch
        invalidateReads(forID: conflict.id, bumpConflictEpoch: false)
        actionErrorMessage = nil

        do {
            let latest = try await service.fetchArtifact(id: conflict.id, version: nil)
            if activeConflictFetchEpoch == epoch {
                activeConflictFetchEpoch = nil
            }
            guard epoch == conflictEpoch, !Task.isCancelled, activeConflict == conflict else {
                return false
            }
            invalidateReads(forID: conflict.id, bumpConflictEpoch: false)
            activeConflict = nil
            if selectedArtifact?.id == conflict.id {
                detailSource = .live
                viewerErrorMessage = nil
            }
            applyRecordUpdate(latest)
            statusBannerMessage = "Reloaded latest (v\(latest.latestVersion))"
            return true
        } catch {
            if activeConflictFetchEpoch == epoch {
                activeConflictFetchEpoch = nil
            }
            guard epoch == conflictEpoch, !Task.isCancelled else {
                return false
            }
            invalidateReads(forID: conflict.id, bumpConflictEpoch: false)
            actionErrorMessage = error.localizedDescription
            return false
        }
    }

    /// Retries a conflicted rename or restore using the latest known `expectedVersion`.
    /// Guards retry identity across any `await` so closing/reopening/mutating invalidates stale retries.
    /// For `.delete` conflicts, NEVER deletes silently — reconciles to the latest record and re-stages
    /// `pendingDeleteArtifact` only if the conflicted artifact is still actively selected.
    @discardableResult
    public func retryConflictWithLatestVersion() async -> Bool {
        guard let conflict = activeConflict, !isMutating, activeConflictFetchEpoch == nil else { return false }
        conflictEpoch &+= 1
        let epoch = conflictEpoch
        let latestRecord: GoatArtifactRecord
        if let remote = conflict.remoteRecord {
            latestRecord = remote
            applyRecordUpdate(remote)
            if selectedArtifact?.id == conflict.id {
                detailSource = .live
                viewerErrorMessage = nil
            }
        } else {
            activeConflictFetchEpoch = epoch
            actionErrorMessage = nil
            do {
                let fetched = try await service.fetchArtifact(id: conflict.id, version: nil)
                if activeConflictFetchEpoch == epoch {
                    activeConflictFetchEpoch = nil
                }
                guard epoch == conflictEpoch, !Task.isCancelled, activeConflict == conflict else {
                    return false
                }
                latestRecord = fetched
                applyRecordUpdate(fetched)
                if selectedArtifact?.id == conflict.id {
                    detailSource = .live
                    viewerErrorMessage = nil
                }
            } catch {
                if activeConflictFetchEpoch == epoch {
                    activeConflictFetchEpoch = nil
                }
                if epoch == conflictEpoch, !Task.isCancelled {
                    actionErrorMessage = error.localizedDescription
                }
                return false
            }
        }

        guard epoch == conflictEpoch, activeConflict == conflict else {
            return false
        }
        activeConflict = nil

        switch conflict.operation {
        case .rename(let attemptedTitle):
            return await renameArtifact(id: conflict.id, to: attemptedTitle)
        case .delete:
            // Never silently delete a newer version — re-stage confirmation only while this exact artifact remains open.
            if selectedArtifact?.id == conflict.id {
                requestDelete(latestRecord)
            }
            return false
        case .restore(let targetVersion):
            guard selectedArtifact?.id == conflict.id else { return false }
            selectedArtifact = latestRecord.withSelectedVersion(targetVersion)
            return await restoreSelectedVersion()
        }
    }

    // MARK: - Internal Helpers

    /// Invalidates in-flight list reads, conflict retries targeting superseded state, and ONLY detail reads
    /// targeting `artifactID`, preserving any concurrent detail fetch for a different artifact.
    private func invalidateReads(forID artifactID: String, bumpConflictEpoch: Bool = true) {
        listGeneration &+= 1
        if bumpConflictEpoch && activeConflict?.id == artifactID {
            conflictEpoch &+= 1
            activeConflictFetchEpoch = nil
        }
        if case .loading = loadState, hasLoadedCatalogOnce {
            loadState = .loaded
        }
        if inFlightDetailArtifactID == artifactID {
            detailGeneration &+= 1
            inFlightDetailArtifactID = nil
            isLoadingArtifactDetail = false
        }
    }

    private func recoverCancelledListLoadIfCurrent(generation: UInt64) {
        guard generation == listGeneration else { return }
        if case .loading = loadState {
            loadState = (hasLoadedCatalogOnce || !artifacts.isEmpty) ? .loaded : .idle
        }
    }

    private func recoverCancelledDetailLoadIfCurrent(generation: UInt64) {
        guard generation == detailGeneration else { return }
        inFlightDetailArtifactID = nil
        isLoadingArtifactDetail = false
    }

    private func record(forID id: String) -> GoatArtifactRecord? {
        if let selected = selectedArtifact, selected.id == id {
            return selected
        }
        return artifacts.first(where: { $0.id == id })
    }

    private func upsertInCatalog(_ updated: GoatArtifactRecord) {
        if let index = artifacts.firstIndex(where: { $0.id == updated.id }) {
            artifacts[index] = updated
        } else {
            artifacts.append(updated)
        }
    }

    private func applyRecordUpdate(_ updated: GoatArtifactRecord) {
        upsertInCatalog(updated)
        if selectedArtifact?.id == updated.id {
            selectedArtifact = updated
        }
    }

    private func syncSelectedFromCatalogIfPresent() {
        guard let selected = selectedArtifact,
              let fresh = artifacts.first(where: { $0.id == selected.id }) else {
            return
        }
        selectedArtifact = fresh.withSelectedVersion(selected.version)
    }

    private func handleMutationError(
        _ error: GoatArtifactsServiceError,
        rollbackTo previous: GoatArtifactRecord,
        operation: GoatArtifactConflict.Operation
    ) {
        if case .versionConflict(let expected, let actual, let latestRecord) = error {
            let reconciled = latestRecord ?? previous
            applyRecordUpdate(reconciled)
            activeConflict = GoatArtifactConflict(
                id: previous.id,
                operation: operation,
                expectedVersion: expected,
                actualVersion: actual,
                remoteRecord: latestRecord,
                message: error.localizedDescription
            )
            actionErrorMessage = error.localizedDescription
        } else {
            applyRecordUpdate(previous)
            actionErrorMessage = error.localizedDescription
        }
    }
}
