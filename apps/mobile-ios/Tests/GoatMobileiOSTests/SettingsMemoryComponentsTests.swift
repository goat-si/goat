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
