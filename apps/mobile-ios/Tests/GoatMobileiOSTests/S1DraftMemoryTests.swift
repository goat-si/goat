import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P16N-01: on iPad the Threads tab reopens its remembered page (RN `workspace-tab-navigation.ts:148-161`), and a discarded draft is gone
/// from RN's draft store, so it never comes back. Native remembered the draft's route after Discard.
@MainActor
final class S1DraftMemoryTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s1-draft-memory-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private func isDraft(_ id: String) -> (GoatRoute) -> Bool {
        { route in
            if case .thread(.draft(let open)) = route { return NewTaskFlowStore.draftID(for: open) == id }
            return false
        }
    }

    func testADiscardedDraftDoesNotComeBackWhenTheThreadsTabReturns() async throws {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}),
            onUnregisteredRoute: { _ in }
        )
        let suite = "S1DraftMemoryTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        let defaults = UserDefaults(suiteName: suite)!
        let workspace = WorkspaceViewModel(
            client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator, fleetUI: FleetUIStore(defaults: defaults)
        )
        await workspace.refresh()
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, _ in })
        let flow = NewTaskDestinations.register(
            into: navigator.registry, workspace: workspace, store: store,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            listPreferences: { ThreadListPreferencesStore(defaults: defaults) }
        )
        await flow.loadContext()
        navigator.usesColumns = true
        navigator.selectTab(.threads)
        store.update("left") {
            $0.environmentId = "mac-studio"
            $0.projectId = "proj-goat"
            $0.text = "typed and left"
        }
        let list = try XCTUnwrap(workspace.pendingNewTaskDrafts)
        let draft = try XCTUnwrap(list.drafts.first { $0.draftId == "left" })
        list.open(draft)
        XCTAssertTrue(navigator.path.contains(where: isDraft("left")), "the draft is the Threads page")

        navigator.selectTab(.inbox)
        navigator.selectTab(.threads)
        XCTAssertTrue(navigator.path.contains(where: isDraft("left")), "a kept draft comes back with its tab")

        list.discard(draft)
        navigator.selectTab(.inbox)
        navigator.selectTab(.threads)
        XCTAssertFalse(navigator.path.contains(where: isDraft("left")), "a discarded draft does not come back: \(navigator.path)")
    }
}
