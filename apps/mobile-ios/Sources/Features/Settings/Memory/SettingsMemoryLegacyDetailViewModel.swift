import Foundation
import Observation

/// Route-level detail view model for a legacy memory item.
/// Port of MemoryDetails, MemoryRevertControl, MemorySource, and MemoryReportRetry in
/// origin/goat2 apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:1229-1946,1977-2069.
@Observable @MainActor
public final class SettingsMemoryLegacyDetailViewModel {
    public struct ForgetIntent: Equatable, Sendable {
        public let operationID: String
        public let expectedHeads: [String]
    }

    public let environmentID: String
    public let memorySpaceID: String
    public let memoryID: String
    public let selectedResolutionID: String?
    public var memoryEnabled: Bool
    public var permissions: SettingsMemoryPermissions
    public var deviceLabels: [String: String]
    public var projects: [SettingsMemoryMoveProjectOption]
    public var threads: [SettingsMemoryMoveThreadOption]

    public private(set) var item: GoatCoreLegacyMemoryItem?
    public private(set) var loadFailed: Bool = false
    public private(set) var history: GoatCoreLegacyMemoryHistoryPage?
    public private(set) var historyCursor: String?
    public let editSession: SettingsMemoryEditSession
    public private(set) var activeEditor: SettingsMemoryEditorViewModel?
    public private(set) var moveModel: SettingsMemoryMoveViewModel?
    public private(set) var exposure: SettingsMemoryExposure

    public private(set) var sourceInput: GoatCoreLegacyMemoryReadSourceInput?
    public private(set) var sourcePage: GoatCoreLegacyMemorySourcePage?
    public var confirmForget: Bool = false
    public private(set) var forgetPending: Bool = false
    public private(set) var forgetRetry: Bool = false
    public private(set) var notice: String?

    public private(set) var selectedRevertResolutionID: String?
    public private(set) var selectedRevertRevisionID: String?
    public private(set) var revertBusy: Bool = false
    public private(set) var revertError: String?
    public private(set) var revertResult: GoatCoreLegacyMemoryRevertResult?

    public private(set) var selectedReportIDs: Set<String> = []
    public private(set) var reportRetryBusy: Bool = false
    public private(set) var reportRetryNotice: String?

    private var forgetIntent: ForgetIntent?
    private var revertIntent: GoatCoreLegacyMemoryRevertInput?
    @ObservationIgnored private var refreshTask: Task<Void, Never>?
    private let client: any GoatCoreClientProtocol
    private let onClose: () -> Void
    private let onMoved: () -> Void
    private let onForgotten: (String, Bool) -> Void

    deinit {
        refreshTask?.cancel()
    }

    public init(
        environmentID: String,
        memorySpaceID: String,
        memoryID: String,
        selectedResolutionID: String?,
        memoryEnabled: Bool,
        permissions: SettingsMemoryPermissions,
        exposure: SettingsMemoryExposure,
        deviceLabels: [String: String],
        projects: [SettingsMemoryMoveProjectOption],
        threads: [SettingsMemoryMoveThreadOption],
        client: any GoatCoreClientProtocol,
        onClose: @escaping () -> Void,
        onMoved: @escaping () -> Void,
        onForgotten: @escaping (String, Bool) -> Void
    ) {
        self.environmentID = environmentID
        self.memorySpaceID = memorySpaceID
        self.memoryID = memoryID
        self.selectedResolutionID = selectedResolutionID
        self.memoryEnabled = memoryEnabled
        self.permissions = permissions
        self.exposure = exposure
        self.deviceLabels = deviceLabels
        self.projects = projects
        self.threads = threads
        self.editSession = SettingsMemoryEditSession(memoryID: memoryID)
        self.client = client
        self.onClose = onClose
        self.onMoved = onMoved
        self.onForgotten = onForgotten
    }

    public var isEditing: Bool { editSession.start != nil && memoryEnabled && activeEditor != nil }
    public var canEdit: Bool {
        permissions.canWrite && memoryEnabled && !forgetPending && !editSession.needsReview && item?.status == "active"
    }
    public var canForget: Bool {
        guard let item, !forgetRetry else { return false }
        return permissions.canWrite && SettingsMemoryLegacyPresentation.presentItem(item).canForget && !forgetPending
    }
    public var canReadOriginal: Bool { permissions.canReadSource }
    public var canMove: Bool { memoryEnabled && permissions.canWrite }

    /// Matches SettingsMemoryRouteScreen.tsx:1558-1560 resolution deep-link target.
    public var selectedResolution: GoatCoreLegacyMemoryHistoryResolution? {
        guard let selectedResolutionID else { return nil }
        return history?.resolutions.first(where: { $0.resolution.resolutionId == selectedResolutionID })
    }

    public func deviceName(for id: String) -> String {
        deviceLabels[id] ?? GoatL10n.sourceText("Unknown device")
    }

    public func resolutionHeading(for entry: GoatCoreLegacyMemoryHistoryResolution) -> String {
        let view = SettingsMemoryLegacyPresentation.presentResolution(entry)
        let summary = "\(view.label) · \(view.providerLabel) · \(view.effectiveModel) · \(deviceName(for: view.resolvingEnvironmentID))"
        return selectedResolutionID == entry.resolution.resolutionId
            ? GoatL10n.sourceText("Selected resolution · \(summary)")
            : summary
    }

    public func originalNumber(for revisionID: String) -> Int {
        guard let index = history?.revisions.firstIndex(where: { $0.revision.revisionId == revisionID }) else { return 0 }
        return index + 1
    }

    public var gapNotice: SettingsMemoryBodyGapNotice? {
        guard item == nil, let seen = editSession.seen else { return nil }
        let gap = SettingsMemoryExposure.bodyGap(seen: seen, now: exposure, memoryID: memoryID)
        return SettingsMemoryBodyGapNotice.resolve(gap: gap, ownRequest: editSession.ownRequest)
    }

    public var exhaustedReports: [GoatCoreLegacyMemoryReportDelivery] {
        (history?.reports ?? []).filter {
            SettingsMemoryLegacyPresentation.isReportRetryCandidate($0, owner: environmentID)
        }
    }

    public func close() {
        onClose()
    }

    /// Clears loaded memory, history, and source data when memory:read is revoked
    /// (SettingsMemoryRouteScreen.tsx:260-271,599-607).
    public func clearForRevokedRead() {
        refreshTask?.cancel()
        refreshTask = nil
        item = nil
        loadFailed = false
        history = nil
        historyCursor = nil
        sourceInput = nil
        sourcePage = nil
        confirmForget = false
        activeEditor = nil
        moveModel = nil
        editSession.close()
    }

    public func updatePermissions(_ updated: SettingsMemoryPermissions, memoryEnabled: Bool) {
        self.permissions = updated
        self.memoryEnabled = memoryEnabled
        guard updated.canRead else {
            clearForRevokedRead()
            return
        }
        activeEditor?.canWrite = updated.canWrite && memoryEnabled
        editSession.reconcile(canWrite: updated.canWrite && memoryEnabled, itemPresent: item != nil, exposure: exposure)
        if editSession.start == nil { activeEditor = nil }
        syncMoveModel()
    }

    public func updateExposure(_ updated: SettingsMemoryExposure) {
        exposure = updated
        editSession.reconcile(canWrite: permissions.canWrite && memoryEnabled, itemPresent: item != nil, exposure: updated)
        if editSession.start == nil { activeEditor = nil }
    }

    public func updateWorkspaceOptions(projects: [SettingsMemoryMoveProjectOption], threads: [SettingsMemoryMoveThreadOption]) {
        self.projects = projects
        self.threads = threads
        syncMoveModel()
    }

    public func load() async {
        guard permissions.canRead else {
            clearForRevokedRead()
            return
        }
        loadFailed = false
        async let readResult: Result<GoatCoreLegacyMemoryItem, any Error> = {
            do {
                let loaded = try await client.readLegacyMemory(
                    environmentID: environmentID,
                    input: .init(memorySpaceId: memorySpaceID, memoryId: memoryID, includeMarks: true, includeScopeVersion: true)
                )
                return .success(loaded)
            } catch {
                return .failure(error)
            }
        }()
        async let historyResult: Result<GoatCoreLegacyMemoryHistoryPage, any Error> = {
            do {
                let page = try await client.loadLegacyMemoryHistory(
                    environmentID: environmentID,
                    input: .init(memorySpaceId: memorySpaceID, memoryId: memoryID, limit: 30, cursor: historyCursor)
                )
                return .success(page)
            } catch {
                return .failure(error)
            }
        }()
        let readOutcome = await readResult
        let historyOutcome = await historyResult
        guard permissions.canRead else {
            clearForRevokedRead()
            return
        }
        switch readOutcome {
        case .success(let loaded):
            item = loaded
            loadFailed = false
            editSession.observeVisibleItem(exposure: exposure)
        case .failure:
            item = nil
            loadFailed = true
            sourceInput = nil
            sourcePage = nil
            confirmForget = false
        }
        if case .success(let page) = historyOutcome {
            history = page
        }
        editSession.reconcile(canWrite: permissions.canWrite && memoryEnabled, itemPresent: item != nil, exposure: exposure)
        if editSession.start == nil { activeEditor = nil }
        syncMoveModel()
    }

    /// SettingsMemoryRouteScreen.tsx:1380-1395,1420-1424
    public func beginEdit() {
        guard canEdit, let item, item.status == "active",
              let scope = item.scope, let revision = item.revision, let payload = item.payload else { return }
        let start = SettingsMemoryEditStart(
            memoryID: item.memoryId,
            revisionID: revision.revisionId,
            scope: scope,
            assertionKind: revision.assertionKind,
            evidence: payload.evidence,
            derivedFromMemoryRevisions: payload.derivedFromMemoryRevisions
        )
        editSession.begin(start: start)
        guard editSession.start != nil else { return }
        editSession.seedDraft(payload.text)
        activeEditor = SettingsMemoryEditorViewModel(
            environmentID: environmentID,
            memorySpaceID: memorySpaceID,
            scope: scope,
            start: start,
            seedText: payload.text,
            edited: false,
            canWrite: permissions.canWrite && memoryEnabled,
            client: client,
            onTextChange: { [weak self] text in
                self?.editSession.handleTextChange(text, originalText: payload.text)
                self?.activeEditor?.edited = self?.editSession.isEdited ?? false
            },
            onSaveStart: { [weak self] in
                self?.editSession.handleSaveStart()
            },
            onSaveSettled: { [weak self] status in
                self?.editSession.handleSaveSettled(status)
            },
            onReviewLatest: { [weak self] in
                self?.reviewLatest()
            },
            onClose: { [weak self] in
                self?.closeEditor()
            }
        )
    }

    public func closeEditor() {
        editSession.close()
        activeEditor = nil
        refreshTask?.cancel()
        refreshTask = Task { [weak self] in await self?.load() }
    }

    public func waitForPendingRefresh() async {
        await refreshTask?.value
    }

    public func reviewLatest() {
        editSession.reviewLatest { [weak self] in
            self?.activeEditor = nil
            Task { await self?.load() }
        }
    }

    public func showAgain() {
        editSession.showAgain { [weak self] in
            Task { await self?.load() }
        }
    }

    public func performForget() async {
        guard permissions.canWrite, !forgetPending else { return }
        if forgetIntent == nil {
            guard let item else { return }
            forgetIntent = ForgetIntent(
                operationID: SettingsMemoryScreenParts.operationID(),
                expectedHeads: SettingsMemoryLegacyPresentation.expectedHeads(for: item)
            )
        }
        guard let activeIntent = forgetIntent else { return }
        let isImported = item?.status == "active"
            && (item?.payload?.evidence.contains(where: { $0.origin == "import" }) ?? false)
        forgetPending = true
        defer { forgetPending = false }
        do {
            let receipt = try await client.forgetLegacyMemory(
                environmentID: environmentID,
                input: .init(
                    memorySpaceId: memorySpaceID,
                    operationId: activeIntent.operationID,
                    memoryId: memoryID,
                    expectedHeads: activeIntent.expectedHeads
                )
            )
            forgetIntent = nil
            forgetRetry = false
            if receipt.outcome == "rejected" {
                notice = GoatL10n.sourceText("Could not forget this memory. Review the record before trying again.")
                return
            }
            onForgotten(memoryID, isImported)
            await load()
        } catch {
            forgetRetry = true
            notice = GoatL10n.sourceText("\(SettingsMemoryScreenParts.failureMessage(error)) Retry uses the same request.")
        }
    }

    public func openSource(for evidence: GoatCoreLegacyMemoryEvidence) async {
        guard canReadOriginal, let thread = evidence.sourceThread, !evidence.messageIds.isEmpty else { return }
        let input = GoatCoreLegacyMemoryReadSourceInput(
            memorySpaceId: memorySpaceID,
            memoryId: memoryID,
            limit: 30,
            sourceThread: thread,
            messageIds: evidence.messageIds
        )
        sourceInput = input
        await loadSource(input: input)
    }

    public func refreshSource() async {
        guard let sourceInput else { return }
        await loadSource(input: sourceInput)
    }

    public func nextSourcePage() async {
        guard let sourceInput, let nextCursor = sourcePage?.nextCursor else { return }
        let paged = GoatCoreLegacyMemoryReadSourceInput(
            memorySpaceId: sourceInput.memorySpaceId,
            memoryId: sourceInput.memoryId,
            limit: sourceInput.limit,
            cursor: nextCursor,
            sourceThread: sourceInput.sourceThread,
            messageIds: sourceInput.messageIds
        )
        self.sourceInput = paged
        await loadSource(input: paged)
    }

    public func closeSource() {
        sourceInput = nil
        sourcePage = nil
    }

    private func loadSource(input: GoatCoreLegacyMemoryReadSourceInput) async {
        do {
            sourcePage = try await client.readLegacyMemorySource(environmentID: environmentID, input: input)
        } catch {
            sourcePage = nil
        }
    }

    public func selectRevertOriginal(resolutionID: String, revisionID: String) {
        selectedRevertResolutionID = resolutionID
        selectedRevertRevisionID = revisionID
        revertError = nil
    }

    public func cancelRevert() {
        selectedRevertResolutionID = nil
        selectedRevertRevisionID = nil
        revertIntent = nil
        revertError = nil
    }

    public func submitRevert(for entry: GoatCoreLegacyMemoryHistoryResolution) async {
        guard permissions.canRevert, !revertBusy,
              selectedRevertResolutionID == entry.resolution.resolutionId,
              let restoredID = selectedRevertRevisionID,
              let item, item.status == "active",
              let revisionID = item.revision?.revisionId,
              let history else { return }
        let view = SettingsMemoryLegacyPresentation.presentRevert(
            item: item, entry: entry, history: history, restoredRevisionID: restoredID
        )
        guard view.canRevert else { return }
        if let existing = revertIntent, existing.expectedHeads.first != revisionID { return }
        let input = revertIntent ?? GoatCoreLegacyMemoryRevertInput(
            memorySpaceId: item.memorySpaceId,
            operationId: SettingsMemoryScreenParts.operationID(),
            memoryId: item.memoryId,
            resolutionId: entry.resolution.resolutionId,
            restoredRevisionId: restoredID,
            expectedHeads: [revisionID]
        )
        revertIntent = input
        revertBusy = true
        revertError = nil
        defer { revertBusy = false }
        do {
            revertResult = try await client.revertLegacyMemoryResolution(environmentID: environmentID, input: input)
            revertIntent = nil
            selectedRevertResolutionID = nil
            selectedRevertRevisionID = nil
            await load()
        } catch {
            revertError = GoatL10n.sourceText("Revert request failed. Retry uses the same request.")
        }
    }

    public func toggleReportSelection(_ reportID: String) {
        if selectedReportIDs.contains(reportID) {
            selectedReportIDs.remove(reportID)
        } else if selectedReportIDs.count < 32 {
            selectedReportIDs.insert(reportID)
        }
    }

    public func retrySelectedReports() async {
        guard permissions.canAdminister, !reportRetryBusy else { return }
        let ids = exhaustedReports.filter { selectedReportIDs.contains($0.reportId) }.prefix(32).map(\.reportId)
        guard !ids.isEmpty else { return }
        reportRetryBusy = true
        defer { reportRetryBusy = false }
        do {
            let result = try await client.resetLegacyMemoryReportAttempts(
                environmentID: environmentID,
                input: .init(memorySpaceId: memorySpaceID, environmentId: environmentID, reportIds: ids)
            )
            reportRetryNotice = SettingsMemoryLegacyPresentation.reportResetLabel(result)
            selectedReportIDs.removeAll()
            await load()
        } catch {
            reportRetryNotice = GoatL10n.sourceText("Report retry was denied or could not be saved. Review the latest reports.")
        }
    }

    public func nextHistoryPage() async {
        guard let next = history?.nextCursor else { return }
        historyCursor = next
        await load()
    }

    public func firstHistoryPage() async {
        guard historyCursor != nil else { return }
        historyCursor = nil
        await load()
    }

    private func syncMoveModel() {
        let candidates = (canMove ? item.flatMap(SettingsMemoryMoveCandidate.from(item:)) : nil).map { [$0] } ?? []
        if let existing = moveModel {
            existing.allowed = canMove
            existing.candidates = candidates
            existing.projects = projects.filter { $0.environmentID == environmentID }
            existing.threads = threads.filter { $0.environmentID == environmentID }
            return
        }
        moveModel = SettingsMemoryMoveViewModel(
            environmentID: environmentID,
            memorySpaceID: memorySpaceID,
            allowed: canMove,
            candidates: candidates,
            projects: projects,
            threads: threads,
            client: client,
            isCurrent: { [weak self] candidate in
                guard let live = self?.item else { return false }
                return candidate.isCurrent(in: [live])
            },
            onMoved: { [weak self] allMoved in
                if allMoved {
                    self?.onMoved()
                } else {
                    Task { await self?.load() }
                }
            }
        )
    }
}
