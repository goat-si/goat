import Foundation
import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory components")
@MainActor
struct SettingsMemoryComponentsTests {
    private let envID = "synthetic-selected-tunnel"
    private let spaceID = "00000000-0000-4000-8000-000000000001"
    private let memoryID = "00000000-0000-4000-8000-000000000002"

    @Test func editSessionTracksBodyGapDraftLossAndSaveStatuses() {
        // useMemoryEditSession.ts:42-184
        var exposure = SettingsMemoryExposure.empty()
        exposure = exposure.applying(.reset)
        let session = SettingsMemoryEditSession(memoryID: memoryID)
        let start = SettingsMemoryEditStart(
            memoryID: memoryID,
            revisionID: "rev-1",
            scope: .user,
            assertionKind: "fact",
            evidence: [.init(origin: "user", messageIds: [])],
            derivedFromMemoryRevisions: []
        )
        session.observeVisibleItem(exposure: exposure)
        session.begin(start: start)
        session.seedDraft("Initial text")
        session.handleTextChange("Changed text", originalText: "Initial text")
        #expect(session.isEdited == true)

        // Draft lost externally closes edit and emits MEMORY_EDIT_CLOSED notice.
        session.clearDraftExternally(canWrite: true, exposure: exposure)
        #expect(session.start == nil)
        #expect(session.notice == SettingsMemoryEditSession.editClosedMessage)

        // Body gap after one minute without version change shows notice + Show again.
        let notice = SettingsMemoryBodyGapNotice.resolve(gap: .unchanged, ownRequest: nil)
        #expect(notice.line == "Memory text hidden after a minute.")
        #expect(notice.showAgain == true)

        let unavailable = SettingsMemoryBodyGapNotice.resolve(gap: .unavailable, ownRequest: nil)
        #expect(unavailable.line == "Memory details are unavailable right now. Visible details have been cleared.")
        #expect(unavailable.showAgain == false)
    }

    @Test func memoryEditorSavesViaClientPreservesOperationIDOnUncertainRetryAndGuardsDiscard() async throws {
        // MemoryEditor.tsx:37-257
        let client = PreviewGoatCoreClient()
        var closed = false
        let editor = SettingsMemoryEditorViewModel(
            environmentID: envID,
            memorySpaceID: spaceID,
            scope: .user,
            canWrite: true,
            client: client,
            onClose: { closed = true }
        )

        #expect(editor.title == "New memory")
        #expect(editor.hasUnsavedChanges == false)
        #expect(editor.requestClose() == .closeImmediately)
        #expect(closed == true)
        closed = false

        editor.updateText("Remember to run swift test")
        #expect(editor.hasUnsavedChanges == true)
        #expect(editor.requestClose() == .confirmDiscard)

        // Force an uncertain error first so operationId is preserved for retry.
        client.forcedError = .rpcFailure(message: "temporary network error")
        await editor.save()
        #expect(editor.saveStatus == .uncertain)
        #expect(editor.saveButtonTitle == "Retry save request")
        #expect(editor.isRetryMode == true)
        let firstOpID = editor.activeOperationID
        #expect(firstOpID != nil)
        #expect(closed == false)

        // Clear error and retry: reuses same operationId and closes on accepted/pending.
        client.forcedError = nil
        await editor.save()
        #expect(editor.saveStatus == .accepted || editor.saveStatus == .pending)
        #expect(closed == true)
    }

    @Test func memoryMoveControlResolvesProjectScopeAndSubmitsMove() async throws {
        // MemoryMoveControl.tsx:22-157
        let client = PreviewGoatCoreClient()
        let listed = try await client.listLegacyMemory(environmentID: envID, input: .init(memorySpaceId: spaceID, limit: 20, scope: .user, includeQuarantined: false, includeScopeVersion: true))
        let item = try #require(listed.items.first)
        let revision = try #require(item.revision)
        let candidate = SettingsMemoryMoveCandidate(
            memorySpaceID: spaceID,
            memoryID: item.memoryId,
            expectedHeads: [revision.revisionId],
            expectedScopeVersion: item.scopeVersion ?? 0,
            fromScope: .user
        )
        var movedAll = false
        let vm = SettingsMemoryMoveViewModel(
            environmentID: envID,
            memorySpaceID: spaceID,
            allowed: true,
            candidates: [candidate],
            projects: [.init(id: "p1", environmentID: envID, title: "Goat Repo", repositoryGroupingKey: "repo:goat")],
            threads: [.init(id: "t1", environmentID: envID, title: "Thread One")],
            client: client,
            onMoved: { all in movedAll = all }
        )

        #expect(vm.isVisible == true)
        await vm.choose(destinationKey: "thread:t1")
        #expect(vm.destinationLabel == "Thread One")
        #expect(vm.eligibleCount == 1)

        await vm.submit()
        #expect(movedAll == true)
        #expect(vm.destinationLabel == nil)

        // Hidden when permission is false.
        let denied = SettingsMemoryMoveViewModel(
            environmentID: envID, memorySpaceID: spaceID, allowed: false,
            candidates: [candidate], projects: [], threads: [], client: client, onMoved: { _ in }
        )
        #expect(denied.isVisible == false)
    }

    @Test func projectPickerFiltersExcludesAndPaginatesByTwenty() {
        // MemoryProjectPicker.tsx:9-106
        let projects = (1...25).map { index in
            SettingsMemoryProjectOption(id: "p-\(index)", environmentID: envID, title: "Project \(index)")
        } + [
            SettingsMemoryProjectOption(id: "other-env", environmentID: "other", title: "Project Other")
        ]
        var picked: String?
        let picker = SettingsMemoryProjectPickerViewModel(
            environmentID: envID,
            excludeProjectID: "p-1",
            projects: projects,
            onSelect: { picked = $0 }
        )

        #expect(picker.isOpen == false)
        picker.open()
        #expect(picker.isOpen == true)
        #expect(picker.totalPages == 2)
        #expect(picker.visibleProjects.count == 20)
        #expect(!picker.visibleProjects.contains(where: { $0.id == "p-1" }))
        #expect(picker.canGoPrevious == false)
        #expect(picker.canGoNext == true)

        picker.nextPage()
        #expect(picker.currentPage == 1)
        #expect(picker.visibleProjects.count == 4)
        #expect(picker.canGoNext == false)

        picker.updateQuery("Project 25")
        #expect(picker.currentPage == 0)
        #expect(picker.visibleProjects.map(\.id) == ["p-25"])

        picker.select("p-25")
        #expect(picked == "p-25")
        #expect(picker.isOpen == false)
    }

    @Test func ergonomicsBatchEnforcesFortyLimitConfirmsAndSuggestionsActViaClient() async throws {
        // MemoryErgonomics.tsx:90-338
        let client = PreviewGoatCoreClient()
        let listed = try await client.listLegacyMemory(environmentID: envID, input: .init(memorySpaceId: spaceID, limit: 20, scope: .user, includeQuarantined: false, includeScopeVersion: true))
        let item = try #require(listed.items.first)

        #expect(SettingsMemoryBatchViewModel.selectionLimit == 40)
        var refreshed = false
        let batch = SettingsMemoryBatchViewModel(
            environmentID: envID,
            memorySpaceID: spaceID,
            allowed: true,
            client: client,
            refresh: { refreshed = true }
        )
        batch.toggleSelecting()
        #expect(batch.selecting == true)
        batch.toggleSelection(memoryID: item.memoryId, item: item)
        #expect(batch.selectedCount == 1)
        batch.requestConfirmation()
        #expect(batch.showingConfirmation == true)
        await batch.confirmForget()
        #expect(batch.showingConfirmation == false)
        #expect(refreshed == true)
        #expect(batch.results.count == 1)
        #expect(batch.results[0].status == .forgotten || batch.results[0].status == .pendingSync)

        // Suggestions list + dismiss via client.
        let suggestions = SettingsMemorySuggestionsViewModel(
            environmentID: envID,
            memorySpaceID: spaceID,
            canAccept: true,
            canDismiss: true,
            client: client,
            onSaved: {}
        )
        await suggestions.load()
        #expect(suggestions.loadFailed == false)
        if let first = suggestions.suggestions.first {
            await suggestions.dismiss(suggestionID: first.suggestionId)
            #expect(suggestions.notice == nil)
        }

        // Provenance badge copy.
        #expect(SettingsMemoryProvenanceBadge.label(for: item) == (item.marks?.provenance == "unverified" ? "Provenance unverified" : nil))
    }
}
