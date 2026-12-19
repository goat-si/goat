import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// #6702 fix round, review items 3 and 4.
@MainActor
final class S8P11DiscardAndSendTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8p11-discard-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private var fileURL: URL { directory.appendingPathComponent("drafts.json") }

    private func makeStore() -> NewTaskDraftStore {
        NewTaskDraftStore(fileURL: fileURL, scheduler: { _, _ in })
    }

    private func makeWorkspace(store: NewTaskDraftStore) async -> (WorkspaceViewModel, NewTaskFlowStore) {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { _ in }
        )
        let suite = "S8P11DiscardAndSendTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let defaults = UserDefaults(suiteName: suite)!
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator, fleetUI: FleetUIStore(defaults: defaults)
        )
        await workspace.refresh()
        let flow = NewTaskDestinations.register(
            into: navigator.registry, workspace: workspace, store: store,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            listPreferences: { ThreadListPreferencesStore(defaults: defaults) }
        )
        await flow.loadContext()
        return (workspace, flow)
    }

    private func firstValue<T>(of type: T.Type, in subject: Any, depth: Int = 0) -> T? {
        if let match = subject as? T { return match }
        guard depth < 16 else { return nil }
        for child in Mirror(reflecting: subject).children {
            if let found = firstValue(of: type, in: child.value, depth: depth + 1) { return found }
        }
        return nil
    }

    /// Item 3: Discard is final. The record is gone on disk at once, a late edit from the open draft (a branch load,
    /// an attachment import finishing, a route remount) cannot bring it back, the draft route closes, and the settings
    /// route closes instead of editing the discarded draft.
    func testDiscardingAnOpenDraftIsFinal() async throws {
        let store = makeStore()
        let (workspace, flow) = await makeWorkspace(store: store)
        store.update("gone") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "throw me away"
        }
        try store.flushNow()
        XCTAssertNotNil(NewTaskDraftStore(fileURL: fileURL).record("gone"), "saved before the discard")
        let list = try XCTUnwrap(workspace.pendingNewTaskDrafts)
        let draft = try XCTUnwrap(list.drafts.first { $0.draftId == "gone" })
        list.open(draft)
        XCTAssertTrue(workspace.navigator.path.contains { route in
            if case .thread(.draft(let open)) = route { return NewTaskFlowStore.draftID(for: open) == "gone" }
            return false
        }, "the draft is open")
        flow.activeDraftId = "gone"

        list.discard(draft)
        XCTAssertNil(store.record("gone"))
        XCTAssertNil(NewTaskDraftStore(fileURL: fileURL).record("gone"), "the removal is written at once, not after a debounce")
        store.update("gone") { $0.workspace.branch = NewTaskBranchRef(name: "main") }
        XCTAssertNil(store.record("gone"), "a late update does not recreate a discarded draft")
        XCTAssertNil(flow.activeDraftId, "the discarded draft is no longer the active one")
        XCTAssertFalse(workspace.navigator.path.contains { route in
            if case .thread(.draft(let open)) = route { return NewTaskFlowStore.draftID(for: open) == "gone" }
            return false
        }, "the discarded draft's screen closes")
        let settings = try XCTUnwrap(workspace.navigator.registry.view(for: .newTaskThreadSettings))
        XCTAssertNotNil(firstValue(of: NewTaskClosingRoute.self, in: settings), "its settings route closes")
    }

    /// Parity pass 14 P14C-09 (RN usePendingTaskListActions.ts:48-58): discarding a draft whose screen has a picker pushed
    /// on it (branch, files) closes those routes and its sheets too, not only the draft's own screen.
    func testDiscardingADraftClosesTheRoutesAndSheetsOnTopOfIt() async throws {
        let store = makeStore()
        let (workspace, _) = await makeWorkspace(store: store)
        store.update("deep") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "has pickers open"
        }
        let list = try XCTUnwrap(workspace.pendingNewTaskDrafts)
        let draft = try XCTUnwrap(list.drafts.first { $0.draftId == "deep" })
        let navigator = workspace.navigator
        let before = navigator.path.count
        list.open(draft)
        navigator.path.append(.newTaskBranch)
        navigator.path.append(.newTaskFiles)
        navigator.presentations.append(GoatPresentedLayer(root: .newTaskThreadSettings))

        list.discard(draft)
        XCTAssertEqual(navigator.path.count, before, "the draft and everything pushed on it close: \(navigator.path)")
        XCTAssertFalse(navigator.path.contains(.newTaskBranch))
        XCTAssertFalse(navigator.path.contains(.newTaskFiles))
        XCTAssertTrue(navigator.presentations.isEmpty, "its sheets close")
    }

    /// Item 4: a change that is not the message (a branch load, the model, the machine) while the first message is in
    /// the outbox must not keep the sent text as a draft that a later tap sends again.
    func testAChangeBesideTheMessageDuringASendDoesNotKeepTheSentText() throws {
        let store = NewTaskDraftStore(fileURL: fileURL, scheduler: { _, work in work() })
        store.update("d") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "send once"
        }
        _ = try store.beginSubmission("d", threadId: "t", commandId: "c", messageId: "m", createdAt: Date())
        store.update("d") { $0.workspace.branch = NewTaskBranchRef(name: "main") }
        XCTAssertTrue(store.completeSubmission("d", messageId: "m"))
        XCTAssertNil(store.record("d"), "the sent text is not left behind as a draft")

        // An edit to the message itself is kept for a new send.
        store.update("e") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "first"
        }
        _ = try store.beginSubmission("e", threadId: "t2", commandId: "c2", messageId: "m2", createdAt: Date())
        store.update("e") { $0.text = "first, then more" }
        XCTAssertTrue(store.completeSubmission("e", messageId: "m2"))
        XCTAssertEqual(store.record("e")?.text, "first, then more")
        XCTAssertNil(store.record("e")?.pendingSubmission)
    }
}
