import XCTest
@testable import GoatMobileiOSCore

/// Keeper walk of 7e0363f550: text typed in a New thread draft, the app terminated and relaunched, and New thread
/// showed an empty composer. RN starts every New thread on a fresh draft too; the unsent draft stays reachable from
/// the Threads tab's Unsent rows (`pending-new-tasks-model.ts:125-170`, `HomeScreen.tsx:809-812`,
/// `usePendingTaskListActions.ts:21-60`). Native saved the draft and listed it nowhere.
@MainActor
final class S8P11PendingDraftListTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8p11-drafts-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private var fileURL: URL { directory.appendingPathComponent("drafts.json") }

    private func makeStore() -> NewTaskDraftStore {
        NewTaskDraftStore(fileURL: fileURL, scheduler: { _, work in work() })
    }

    private func makeWorkspace(store: NewTaskDraftStore) async -> (WorkspaceViewModel, NewTaskFlowStore) {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        let suite = "S8P11PendingDraftListTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let defaults = UserDefaults(suiteName: suite)!
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator, fleetUI: FleetUIStore(defaults: defaults)
        )
        await workspace.refresh()
        let flow = NewTaskDestinations.register(
            into: navigator.registry,
            workspace: workspace,
            store: store,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            listPreferences: { ThreadListPreferencesStore(defaults: defaults) }
        )
        await flow.loadContext()
        return (workspace, flow)
    }

    func testADraftTypedBeforeARestartIsListedAndOpensWithItsText() async throws {
        let before = makeStore()
        before.update("draft-a") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "Fix the login race"
        }
        before.update("empty") { $0.environmentId = "mac-studio"; $0.projectId = "proj-goat" }
        before.update("no-project") { $0.text = "loose text" }
        try before.flushNow()

        // Relaunch: a new store reads the file, as the app does at launch.
        let (workspace, _) = await makeWorkspace(store: makeStore())
        let list = try XCTUnwrap(workspace.pendingNewTaskDrafts, "the New thread lane gives the Threads tab its drafts")
        XCTAssertEqual(list.drafts.map(\.draftId), ["draft-a"], "only drafts with a project and content are listed")
        let draft = try XCTUnwrap(list.drafts.first)
        XCTAssertEqual(draft.title, "Fix the login race")
        XCTAssertEqual(list.projectTitle(for: draft), "goat")

        list.open(draft)
        guard case .thread(.draft(let route))? = workspace.navigator.path.last else {
            return XCTFail("opening the row pushes its draft, not a new one")
        }
        XCTAssertEqual(NewTaskFlowStore.draftID(for: route), "draft-a")
        XCTAssertEqual(route.environmentId, "mac-studio")
        XCTAssertEqual(route.projectId, "proj-goat")
    }

    func testTypingInADraftListsItAndDiscardRemovesIt() async throws {
        let store = makeStore()
        let (workspace, _) = await makeWorkspace(store: store)
        let list = try XCTUnwrap(workspace.pendingNewTaskDrafts)
        XCTAssertTrue(list.drafts.isEmpty)
        store.update("draft-b") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-kim-wiki"
            $0.text = "  Write\n the   docs "
        }
        XCTAssertEqual(list.drafts.map(\.title), ["Write the docs"], "a saved draft shows up without a reload")
        XCTAssertEqual(PreviewGoatCoreClient.unsentThreadTitle(text: " ", attachmentCount: 1), "1 attachment")
        XCTAssertEqual(PreviewGoatCoreClient.unsentThreadTitle(text: "", attachmentCount: 0), "New thread")
        list.discard(try XCTUnwrap(list.drafts.first))
        XCTAssertTrue(list.drafts.isEmpty)
        XCTAssertNil(store.record("draft-b"))
    }

    /// Review of ea1fee4978 (P1): a send whose outbox answer never came (or failed after the draft was marked) leaves
    /// the pending submission on the record. RN keeps such a task listed (\`pending-new-tasks-model.ts:120-137\`, "Sends
    /// on reconnect"). It stays listed here, opens its draft so the next send reuses the same ids, and offers no
    /// Discard: its saved attachments may still belong to the outbox.
    func testADraftWhoseSendDidNotResolveStaysListedWithoutDiscard() async throws {
        let before = makeStore()
        before.update("draft-c") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "Ship the hotfix"
        }
        _ = try before.beginSubmission("draft-c", threadId: "t-1", commandId: "c-1", messageId: "m-1", createdAt: Date())

        let (workspace, _) = await makeWorkspace(store: makeStore())
        let list = try XCTUnwrap(workspace.pendingNewTaskDrafts)
        let draft = try XCTUnwrap(list.drafts.first, "the unresolved send is still listed")
        XCTAssertEqual(draft.draftId, "draft-c")
        XCTAssertTrue(draft.isSending)
        XCTAssertFalse(draft.canDiscard)
        // Review round 2 (P1): nothing retries an enqueue that never reached the outbox, so the row promises no delivery.
        XCTAssertEqual(draft.statusLabel, "Not sent")
        let spoken = ThreadPendingDraftRow.accessibilityLabel(draft: draft, projectTitle: "goat", machineLabel: nil)
        XCTAssertEqual(spoken, "Ship the hotfix, not sent, goat")
        let source = try String(
            contentsOf: URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
                .deletingLastPathComponent().appendingPathComponent("Sources/Features/Threads/List/ThreadPendingDraftRow.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(source.contains("Sends on reconnect"), "the row shows the model's label, never a delivery promise")
        list.discard(draft)
        XCTAssertNotNil(list.drafts.first, "Discard does nothing while the send is unresolved")
    }

    func testFiltersFollowTheThreadsListAndPlacementFollowsRN() {
        let a = NewTaskPendingDraft(draftId: "a", environmentId: "mac-studio", projectId: "p1", title: "Ship the fix",
                                    branch: "main", updatedAt: Date(timeIntervalSince1970: 2))
        let b = NewTaskPendingDraft(draftId: "b", environmentId: "macbookpro2", projectId: "p2", title: "Write docs",
                                    branch: nil, updatedAt: Date(timeIntervalSince1970: 1))
        XCTAssertEqual(NewTaskPendingDrafts.filtered([a, b], machineID: "macbookpro2", projectKey: nil, searchQuery: "").map(\.draftId), ["b"])
        XCTAssertEqual(NewTaskPendingDrafts.filtered([a, b], machineID: nil, projectKey: "mac-studio:p1", searchQuery: "").map(\.draftId), ["a"])
        XCTAssertEqual(NewTaskPendingDrafts.filtered([a, b], machineID: nil, projectKey: nil, searchQuery: " DOCS ").map(\.draftId), ["b"])

        XCTAssertEqual(ThreadsTabView.pendingInsertion(in: [], hasPending: true).index, 0)
        let withDivider: [ThreadListItem] = [.priorityHeader(count: 1), .threadsDivider]
        XCTAssertEqual(ThreadsTabView.pendingInsertion(in: withDivider, hasPending: true).index, 2)
        let priorityOnly: [ThreadListItem] = [.priorityHeader(count: 0), .shelfHeader(.settled, count: 2, expanded: false)]
        let placed = ThreadsTabView.pendingInsertion(in: priorityOnly, hasPending: true)
        XCTAssertEqual(placed.index, 1)
        XCTAssertFalse(placed.addsThreadsLabel, "the shelf below is called Threads")
        let noShelf: [ThreadListItem] = [.priorityHeader(count: 0), .shelfHeader(.snoozed, count: 2, expanded: false)]
        XCTAssertTrue(ThreadsTabView.pendingInsertion(in: noShelf, hasPending: true).addsThreadsLabel)
    }
}
